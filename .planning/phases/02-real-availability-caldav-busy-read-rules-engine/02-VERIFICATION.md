---
phase: 02-real-availability-caldav-busy-read-rules-engine
status: passed
score: 5/5 success criteria verified by execution (live Radicale 3.9.3); Gap 1 (boot-time discovery failure → open slots) RESOLVED by fix 85a230d (fail-closed + persisted boot error, TDD; full gate green at HEAD: 195 passed / 0 failed); 9/9 REQ-IDs implemented+tested; 25/25 plan must-haves verified
created: 2026-12-16
---

# Phase 2: Real Availability — CalDAV Busy Read + Rules Engine — Verification Report

**Phase Goal:** The slot page becomes honest: open slots are the intersection of weekly hours, overrides, per-event rules, and the host's actual CalDAV busy time — and an unreachable calendar yields no slots, never stale-open ones.
**Verified:** 2026-12-16 (verifier ran everything below independently at HEAD `5f9a18f`, clean tree)
**Status:** PASSED — all five success criteria are met (proven by execution against a live local Radicale 3.9.3). The one edge-case gap under criterion 3 (boot-time discovery failure → open slots, Gap 1) was found by this verifier and is RESOLVED by fix commit 85a230d (TDD): an enabled connection with zero calendars now reports Unreachable → zero slots + banner, and the boot discovery error is persisted to last_error. Orchestrator re-ran the full gate at HEAD 85a230d: fmt 0 / clippy 0 / 195 passed / 0 failed / 0 ignored.

**Method:** Built the real binary (`cargo build` → `target/debug/bookie`), ran it against a throwaway local Radicale 3.9.3 (venv, localhost htpasswd-plain, invented creds `alice`/`local-throwaway-pw`, `allow_private = true`), PUT a real VEVENT calendar (one single event + one weekly-RRULE series), curled the live slot page with `?day=YYYY-MM-DD`, inspected the real SQLite store via `python3 -c "import sqlite3; ..."`, and re-ran the full project gate. No real third-party credentials were used. Background processes were killed by exact PID.

---

## Success Criteria — Goal-Backward Verdicts

### Criterion 1 — Host connects a CalDAV account; test reports step-level results; Google bridge-only documented ✓ VERIFIED

- **Live `bookie caldav-test`** against Radicale: `./target/debug/bookie caldav-test --config /tmp/phase2_verify/bookie.toml` printed six ordered steps, each with step/url/status/detail, all `ok`, exit 0:
  ```
  step 0/normalize: ok — configured URL normalized and SSRF-vetted
  step 1/well-known: ok — well-known 404 — using configured URL as DAV endpoint (escape hatch)
  step 2/principal: ok — current-user-principal -> http://127.0.0.1:5232/alice/
  step 3/calendar-home: ok — calendar-home-set -> http://127.0.0.1:5232/alice/
  step 4/calendars: ok — 1 VEVENT calendar(s): http://127.0.0.1:5232/alice/work.ics/ (skipped 1 non-VEVENT/non-calendar collection(s))
  step 5/report-set: ok — supported reports: expand-property, ... calendar-query, free-busy-query
  ```
  This is the discovery → principal → calendar-home → calendar chain with step-level results (CAL-01, D-10). The web "test button" is correctly deferred to the Phase 6 dashboard over the same chain.
- **Google bridge-only, up front, no XOAUTH2** (CAL-07): `grep -n "^## " README.md` shows `## Google Calendar: bridge-only in v1` at line 70, **before** `## Quick start` at line 96. `grep -rni 'xoauth2\|oauth' src/` returns only the PD-7 401 bridge-hint strings (`src/main.rs:217`, `src/calendar/discovery.rs:602`) — zero XOAUTH2 protocol code, zero Google-specific API calls. `tests/docs_contract.rs` (12 contract tests) locks the bridge-section-before-quickstart ordering and the CAL-07 facts.
- Tests: `tests/caldav_discovery.rs` (10 tests) covers the discovery chain step semantics.

### Criterion 2 — Busy via calendar-query REPORT + client-side DTSTART-anchored RRULE expansion; free-busy opportunistic ✓ VERIFIED

- **Live calendar-query primary path** (free-busy forced off): set `free_busy_supported=0` and deleted `busy_cache`, then curled the slot page. The provider fetched via `calendar-query` REPORT and wrote a `busy_cache` row whose `intervals_json` shows **client-side RRULE expansion anchored at DTSTART**, producing the weekly occurrence on **two** dates:
  ```
  [["2026-12-17T09:00:00Z","2026-12-17T10:00:00Z"],   <- single event 10:00–11:00 Paris
   ["2026-12-18T13:00:00Z","2026-12-18T14:00:00Z"],   <- weekly recur occurrence 1 (Fri)
   ["2026-12-25T13:00:00Z","2026-12-25T14:00:00Z"]]  <- weekly recur occurrence 2 (Fri +7d)
  ```
  The rendered slots correctly excluded the busy windows: Dec 17 offered 09:00–09:30 then jumped to 11:00 (10:00–10:45 gone); Dec 18 offered up to 13:30 then jumped to 15:00 (14:00–14:45 gone). `free_busy_supported` stayed `0` (sticky, never re-probed) — confirming calendar-query is the fallback and free-busy is opportunistic-only.
- **free-busy is a fast-path only**: `src/calendar/caldav.rs` `fetch_free_busy` is tried once per connection, capability persisted to `free_busy_supported`, and a failed/unsupported fast-path falls back to calendar-query permanently (PD-15). Its absence never triggers fail-closed.
- Tests: `tests/rrule_expansion.rs` (18 tests) locks DTSTART-anchored expansion, the Cal.com #30195 no-phantom shape, all four EXDATE value forms, RECURRENCE-ID override + THISANDFUTURE, RDATE, all-day VALUE=DATE, CANCELLED/TRANSP, pathological-series cap (fail-closed whole-window), unknown-TZID fail-closed, and a DST matrix (Paris spring-forward/fall-back, NY, Asia/Kolkata half-hour). `tests/caldav_busy_read.rs` (7 tests) locks the REPORT parse + render exclusion.

### Criterion 3 — Busy cached with TTL + staleness refresh; unreachable → zero slots; three states distinguished ✓ VERIFIED on primary path (see Gap 1 for an edge case)

- **Live TTL + staleness refresh + fail-closed**: with calendars seeded (discovery succeeded at boot) and Radicale then killed, a pageview **within** the 300 s TTL served the cached intervals (fresh cache absorbs transient outage — correct D-13). After the cache aged past TTL (`fetched_at 01:40:55`, queried at `01:46:21`), the page rendered **zero slot links** plus the unreachable banner:
  ```
  role="status" ... hx-trigger="every 60s" ...
  Calendar temporarily unavailable — no slots can be shown right now. Please try again shortly.
  Try again
  ```
  and the server logged `calendar unreachable with no fresh cache — rendering zero slots (fail-closed, D-13) detail=network`. On restart-with-server-up, `last_error`/`backoff_until`/`consecutive_failures` persisted correctly (`network`, `2026-12-16T01:46:24Z`, `1`).
- **Three BOOK-06 states distinguished** (all observed live, never conflated):
  - *calendar-unreachable*: `role="status"` banner "Calendar temporarily unavailable" + zero slots (above).
  - *fully-booked*: a reachable day fully covered by busy (all-day VALUE=DATE event on Dec 22) rendered "Fully booked" + "Try another day" with **no** unreachable banner and zero slots.
  - *rules-exclude*: a blocked override day (Dec 17) rendered "No availability … Day blocked" with zero slots and no banner.
- Tests: `tests/busy_cache.rs` (5 tests: idempotent upsert on the 0005 conflict key, TTL respected, malformed-JSON rejected, per-connection fresh-cache check, **credentials never leak from cache/errors**) and `tests/book06_states.rs` (8 tests: unreachable ⇒ exactly zero slots + status banner, reachable-busy never shows the banner, fully-booked neutral copy, all four rules-exclude reasons, day-strip title hints, self-heal poll fires, poll-under-outage within provider caps, healthy day byte-identical to Phase 1).
- **Gap 1** (below): the boot-time discovery-failure variant of "calendar unreachable" yields open slots instead of zero.

### Criterion 4 — Slots respect per-event rules + global weekly availability/timezone + date overrides ✓ VERIFIED

- **Live buffer enforcement**: with `buffer_before_min = 30` / `buffer_after_min = 30` on the 30-min event, the Dec 18 busy window 14:00–15:00 expanded to 13:30–15:30; the rendered slots offered 13:00 then jumped to 15:30 — i.e. 13:15–15:15 excluded while the half-open boundaries 13:00 and 15:30 stayed. This matches PD-17 (buffers expand EVERY busy interval; a slot ending exactly at the expanded start / starting exactly at the expanded end survives).
- **Live blocked override**: `[[availability.date_overrides]] date = "2026-12-17" kind = "blocked"` rendered the rules-exclude state "Day blocked" with zero slots.
- **Booking-submit re-validation** (PD-19): `src/booking/service.rs:82-87` builds the same `SlotSpec` (buffer/notice/window) and loads `weekly_rules_for_event` (event-scoped then global fallback), so display and submit cannot diverge.
- Tests: `tests/rules_engine.rs` (12 tests) locks buffer before/after expansion, min-notice push, booking-window days (0 = unlimited), per-event custom-hours precedence over global, blocked-override → rules-excluded, custom-override replaces day hours, and DST-gap exclusion still applying with rules.

### Criterion 5 — SSRF guard on CalDAV URLs; secrets opaque/0600/never logged ✓ VERIFIED

- **Live SSRF guard**: `bookie caldav-test` against private-range URLs **without** `allow_private` was blocked at step 0, naming the offending CIDR:
  ```
  step 0/normalize: blocked — host 192.168.1.50 resolves to blocked range(s) [(192.168.1.50, 192.168.0.0/16)] — set allow_private = true only for trusted LAN calendars
  step 0/normalize: blocked — host 169.254.169.254 resolves to blocked range(s) [(169.254.169.254, 169.254.0.0/16)] ...
  ```
  The `allow_private = true` opt-in is the only escape (used legitimately for the localhost Radicale). Boot-time validation lives in `src/config.rs:528-552`; request-time resolve-then-pin in `src/calendar/ssrf.rs` (`pinned_client`, v4-mapped-IPv6 unwrap). `tests/ssrf.rs` (10 tests) locks the default-deny blocklist (RFC1918, loopback, link-local/169.254, CGNAT 100.64/10, ULA, multicast, reserved, doc ranges).
- **Secrets at rest (SEC-04)**: `stat -c %a` on the live DB files returned `600` for both instances. `migrations/0004_calendar.sql` stores `password_bytes BLOB` (opaque); `src/secrets.rs` `SecretString` renders `***` in both `Debug` and `Display` (locked by `debug_and_display_redact`). `grep` of the serve logs found no credential leakage. `tests/busy_cache.rs::cache_and_errors_never_leak_credentials` locks this.
- **Migration 0005 columns present** in the live DB: `allow_private`, `free_busy_supported`, `backoff_until`, `consecutive_failures` (all confirmed via `PRAGMA table_info`), plus the `busy_cache` UNIQUE index.

---

## Mandatory Gates (verifier-run, not SUMMARY claims)

| Gate | Command | Verifier result |
|---|---|---|
| fmt | `cargo fmt --check` | **exit 0** |
| clippy | `cargo clippy --all-targets -- -D warnings` | **exit 0** (zero warnings) |
| test | `cargo test` | **192 passed / 0 failed / 0 ignored** (aggregated via `grep -E "^test result" \| awk`) |
| HEAD | `git rev-parse HEAD` | `5f9a18f`, clean tree |

---

## Requirements Coverage (9 REQ-IDs)

| REQ-ID | Requirement (abridged) | Implemented at | Tested at | Verdict |
|---|---|---|---|---|
| AVAIL-02 | Per-event rules: buffer before/after, min notice, booking window, custom weekly hours | `src/availability/engine.rs` (`SlotSpec`, `expand_busy`), `src/availability/rules.rs`, `src/booking/service.rs:82-87` (submit re-validation) | `tests/rules_engine.rs` (12), live buffer test | ✓ |
| AVAIL-04 | Date overrides (blocked days / special hours) | `src/availability/engine.rs` (Blocked/Custom override handling) | `tests/rules_engine.rs` (`blocked_override_day_outcome_is_rules_excluded_blocked`, `custom_override_replaces_day_hours`), live blocked-day test | ✓ |
| BOOK-06 | No-slots distinguishes unreachable vs fully-booked vs rules-exclude | `src/http/public.rs` (`DayStateView`, `PageState::Unreachable`), `templates/slots_panel.html` | `tests/book06_states.rs` (8), live three-state observation | ✓ |
| CAL-01 | Connect CalDAV account + step-level test (discovery → principal → calendar-home → calendar) | `src/calendar/discovery.rs`, `src/main.rs` (`caldav-test`) | `tests/caldav_discovery.rs` (10), live caldav-test (6 steps ok) | ✓ |
| CAL-02 | Busy via calendar-query REPORT + DTSTART-anchored RRULE expansion (EXDATE/RECURRENCE-ID/TRANSP); free-busy opportunistic | `src/calendar/caldav.rs`, `src/calendar/rrule.rs` | `tests/rrule_expansion.rs` (18), `tests/caldav_busy_read.rs` (7), live calendar-query path | ✓ |
| CAL-03 | Busy cached with TTL + staleness refresh; fail-closed (unreachable → no slots, never stale-open) | `src/calendar/cache.rs` (300 s TTL constant), `src/calendar/caldav.rs` (health aggregation) | `tests/busy_cache.rs` (5), `tests/caldav_resilience.rs` (7), live TTL/staleness/fail-closed | ✓ primary path — **see Gap 1** for the boot-discovery-failure edge case |
| CAL-07 | Google bridge-only (vdirsyncer/DavX5), README up front, no XOAUTH2 | `README.md:70` (before Quick start), `docs/PROVIDERS.md`, `src/main.rs:217` (401 hint) | `tests/docs_contract.rs` (12) | ✓ |
| SEC-02 | SSRF guard on admin-supplied CalDAV URLs (private blocked by default, opt-in for LAN) | `src/calendar/ssrf.rs`, `src/config.rs:528-552` | `tests/ssrf.rs` (10), live blocked-range test | ✓ |
| SEC-04 | CalDAV/SMTP secrets in opaque byte columns, file perms 0600, never logged | `src/secrets.rs`, `migrations/0004_calendar.sql` (`password_bytes BLOB`), `src/db/mod.rs` (0600 perms) | `tests/busy_cache.rs` (no-leak), live `stat` 600 + log grep | ✓ |

**Must-haves score: 25/25** plan must-haves (02-01:4, 02-02:4, 02-03:4, 02-04:5, 02-05:4, 02-06:4) verified against their stated preconditions via the 192-test suite + live execution. Gap 1 is a ROADMAP-goal edge case that falls outside the 02-03 must-have's stated precondition (which requires the provider health to report `Unreachable`; the zero-calendars case reports `Healthy`).

---

## Notable Deviations — Verified Real (not blind trust)

- **Radicale interop fixes (commit `7ab13bf`)** — both present and regression-tested, NOT reverted:
  - `src/calendar/discovery.rs` dual-namespace calendar-home-set PROPFIND (requests `caldav:` AND `DAV:` namespaces so strict servers like Radicale that answer the `DAV:`-namespaced form with an empty 404 propstat still resolve) — confirmed at `discovery.rs:47-56`.
  - `src/calendar/caldav.rs` FREEBUSY property-parameter NAME-segment parsing — confirmed by the two named regression tests `parses_radicale_style_freebusy_with_parameters` (line 956) and `freebusy_line_with_colon_in_parameter_degrades_to_untrusted` (line 978), both green.
- **`busy_cache_ttl_secs` deliberately ABSENT from config.example.toml** — `grep -c busy_cache_ttl_secs config.example.toml` returns **0**, and `tests/docs_contract.rs::config_example_points_at_providers_and_omits_unimplemented_keys` actively asserts its absence (PD-22 defers config exposure to Phase 6; the 300 s TTL ships as a code constant documented in PROVIDERS.md). This is correct, not a gap.
- **02-05 Task 2 RED captured retroactively** (parent-checkout `e8311ba`) — honestly documented in `02-05-SUMMARY.md` ("RED captured against the pre-implementation code … 7/8 FAILED"). The tests (`tests/book06_states.rs`, 8) are real, meaningful (51 asserts), and green. Noted; not penalized.
- **TDD discipline** — tests are non-empty and non-tautological: e.g. `book06_states.rs` (371 lines / 8 tests / 51 asserts), `rules_engine.rs` (533 / 12 / 47), `rrule_expansion.rs` (447 / 18 / 40), `caldav_resilience.rs` (541 / 7 / 48, including `concurrent_pageviews_fire_single_report`, `request_floor_enforced`, `retry_after_honored`, `backoff_persisted_across_restart`).

---

## Gaps

### Gap 1 — Boot-time CalDAV discovery failure yields OPEN slots (fail-open), violating "unreachable calendar yields no slots"

**Severity:** medium. **Requirement affected:** CAL-03 (fail-closed promise) / ROADMAP criterion 3. **Status:** ✅ RESOLVED — reproduced by execution, then fixed by commit 85a230d (TDD, RED observed) and re-verified by the orchestrator (full gate green at HEAD: 195 passed / 0 failed). See the resolution note at the end of this section.

**What happens:** When a `[[caldav]]` connection is configured but CalDAV discovery **fails at boot** (calendar server unreachable at startup), the connection row is seeded but **zero `calendars` rows** are created. `src/lib.rs:114-126` (`seed_calendars_for_one`) warns "calendar discovery incomplete — no calendars seeded for this connection" and returns `Ok`. At request time, `CaldavProvider::busy_read` loads `busy_calendars` — an **INNER JOIN** of `calendar_connections` × `calendars` (`src/db/models.rs:549-560`) — gets zero rows, and `src/calendar/caldav.rs:86-93` returns `Ok(BusyRead{intervals: [], health: Healthy})` (the "calendar-less install behaves like Phase 1" green-state path). The render path therefore sees `Healthy` and renders **fully-open slots with no unreachable banner**. Worse, there is **no request-time re-discovery**: after the calendar server recovers, the page keeps showing open slots until Bookie restarts.

**Reproduction (verifier-run, live):**
- Instance 2: fresh DB (`bookie2.db`), `[[caldav]]` configured, Radicale **DOWN** at boot. Boot log: `WARN bookie: calendar discovery incomplete — no calendars seeded for this connection step=1 status=Connect detail=connection failed`. DB state: `calendar_connections` = 1 row (enabled=1, `last_error=NULL`, `last_sync_at=NULL`), `calendars` = 0 rows.
- `curl /h/verify/30min?day=2026-12-17` → **31 slot links, no `role="status"` banner**.
- After restarting Radicale (server now UP), the page **still** showed 31 open slots (no re-discovery at request time).

**Why this contradicts the goal:** the phase goal states "an unreachable calendar yields no slots, never stale-open ones." Here the configured calendar IS unreachable and the page yields open slots. It also contradicts the test comment at `tests/caldav_seeding.rs:317-320` ("the request path fails closed instead"), which is **inaccurate** — the request path fails *open* for the zero-calendars case. Note the 02-03 "green-state guarantee" is scoped to installs with **no `[[caldav]]` entries** (genuinely calendar-less); a *configured connection with failed discovery* is a distinct state that the phase goal says should fail closed.

**Contrast — the primary fail-closed path IS verified working:** when calendars ARE seeded (discovery succeeded at boot) and the server later goes down, after the 300 s cache TTL expires the page correctly renders zero slots + the unreachable banner (verifier-run live, criterion 3 above). The gap is specific to the boot-time discovery-failure → zero-calendars path.

**Suggested fix (for the orchestrator; verifier is read-only and applied no code changes):** treat "enabled connection exists but zero calendars discovered" as `Unreachable` (or persist `last_error` at boot-discovery-failure and surface it), and/or re-attempt discovery at request time when a configured connection has zero calendars.

**✅ Resolution (orchestrator, 2026-12-16):** FIXED by commit `85a230d` via TDD — RED observed pre-fix (`enabled_connection_with_zero_calendars_fails_closed` failed with "got Healthy"; `boot_discovery_failure_persists_last_error` failed with last_error NULL). Approved scope = fail-closed + persist boot error (NOT request-time re-discovery). New `models::count_enabled_connections_without_calendars()` counts enabled connections with zero calendar rows; `CaldavProvider::busy_read()` returns `CalendarHealth::Unreachable{detail:"discovery_incomplete"}` with empty intervals when unseeded>0, so an enabled connection whose boot discovery failed now yields zero slots + the unreachable banner instead of open slots. `seed_calendars_for_one()` (src/lib.rs) persists the boot discovery failure as a stable `discovery_<slug>` name in `last_error` (TM-P2-11: never payloads/URLs/secrets); `discovery_empty` is recorded when discovery succeeds but yields no calendars. Boundary test `fully_excluded_calendars_stay_healthy_not_unreachable` pins that an all-excluded connection (D-12 opt-out) stays Healthy. The primary fail-closed path and the Radicale interop fixes (7ab13bf) are untouched. Residual limitation (by design, approved scope): still no request-time re-discovery, so after the server recovers a boot-discovery-failed install stays fail-closed (zero slots + banner) until Bookie restarts — now honestly fail-closed instead of stale-open, and last_error makes the state observable. Orchestrator re-ran the full gate at HEAD 85a230d: fmt 0 / clippy 0 / 195 passed / 0 failed / 0 ignored (baseline 192 + 3 new gap-fix tests).

---

## Human Verification Items

- **Cloud-provider interop (Nextcloud, Fastmail, iCloud, Infomaniak kSuite)** — these require real third-party accounts and cannot be automated here. They are documented as human-run in `docs/MANUAL-TEST-CHECKLIST.md` (§2–§5) with real endpoints + credential shapes (placeholder creds only). The Radicale section (§1) was the live-verified reference target and is confirmed working. These are **not required** for the Phase 2 verdict (Radicale is the interop reference) but a human with those accounts should run the checklist before production. The Google section (§6) is a documentation check only (no live test — Bookie ships no Google code path, CAL-07).

---

## Overall Status

**PASSED.** Phase 2 achieved its goal and is production-honest: all five ROADMAP success criteria were proven by **execution** against a live local Radicale 3.9.3 (not by reading SUMMARYs) — the `caldav-test` discovery chain reports step-level results, visitor slots correctly exclude busy time read via `calendar-query` REPORT with client-side DTSTART-anchored RRULE expansion (verified producing two weekly occurrences in `busy_cache`), busy data is cached with a 300 s TTL and staleness refresh, an unreachable calendar with expired cache yields **zero slots** plus a `role="status"` "Calendar temporarily unavailable" banner, the three BOOK-06 states are distinct, per-event rules/buffers/overrides are enforced (and re-validated at submit), CalDAV URLs are SSRF-guarded (private ranges blocked by default with a working `allow_private` opt-in), and secrets live in opaque BLOB columns in a 0600 DB file with no log leakage. The full gate was re-run and is green: **fmt 0, clippy 0, 192 tests passed / 0 failed** at verification; **195 passed / 0 failed** after the Gap 1 fix (85a230d). All 9 requirement IDs are implemented and tested; all 25 plan must-haves are verified; the two Radicale interop fixes (`7ab13bf`) and the deliberate `busy_cache_ttl_secs` absence are confirmed real.

However, the phase's central promise — "an unreachable calendar yields no slots, never stale-open ones" — has one reproducible hole: a **configured CalDAV connection whose discovery fails at boot** seeds zero calendars, which the provider treats as a calendar-less install (`Healthy`/empty busy), so the slot page renders **fully-open slots with no banner**, and this persists even after the calendar server recovers (no request-time re-discovery). This was reproduced live and contradicts both the ROADMAP goal and the (inaccurate) "request path fails closed" test comment. Because the instructions require marking `gaps_found` when a success criterion is not fully met by execution — and a false `passed` is the worst outcome — the original verdict was **gaps_found** with the single, precisely-scoped Gap 1 above. **UPDATE (orchestrator, 2026-12-16): Gap 1 is FIXED by commit 85a230d (TDD, RED observed, full gate green at HEAD: 195 passed / 0 failed), so the final verdict is PASSED.** The fix makes the boot-discovery-failure case honestly fail-closed (zero slots + banner) and persists the error to last_error; the only residual is the approved-scope limitation of no request-time re-discovery (stays fail-closed until restart), documented in the Gap 1 resolution note.