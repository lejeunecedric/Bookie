# Phase 2: Real Availability — CalDAV Busy Read + Rules Engine - Context

**Gathered:** 2026-12-14
**Status:** Ready for planning

> **NOTE — defaults locked:** The user selected the discussion area
> ("Connexion CalDAV & test button") but the follow-up clarify form timed
> out unanswered (2026-12-14). All decisions below are Claude-recommended
> defaults applied after that timeout, following the Phase 1 precedent.
> They MAY be overridden by the user at any time before or during planning.

<domain>
## Phase Boundary

The slot page becomes honest: open slots are the intersection of weekly
hours ∩ date overrides ∩ per-event rules ∩ the host's actual CalDAV busy
time — and an unreachable calendar yields **no slots, never stale-open
ones** (fail-closed is a product promise, REQUIREMENTS Notes).

Delivers: CAL-01 (connect account + step-level test), CAL-02 (busy via
`calendar-query` REPORT + client-side RRULE expansion; `free-busy-query`
opportunistic only), CAL-03 (busy cache TTL + staleness refresh,
fail-closed), CAL-07 (Google bridge-only, documented), AVAIL-02 (per-event
rules enforcement: buffer/min-notice/window/custom hours — fields already
parsed since Phase 1, inert), AVAIL-04 (date overrides), BOOK-06 (three
distinct no-slot states), SEC-02 (SSRF guard on CalDAV URLs), SEC-04
(opaque secret columns, 0600, never logged).

Out of this phase (fixed boundary): race-proof claiming + tokens
(Phase 3), email/outbox (Phase 4), write-back saga (Phase 5), dashboard
CRUD + admin auth (Phase 6), packaging proof (Phase 7). CalDAV here is
**read-only**; writes land in Phase 5.

</domain>

<decisions>
## Implementation Decisions

### Connection & test surface (area discussed)
- **D-10 (default after timeout):** Connection is config-driven: `[[caldav]]`
  entries (url/username/password, already parsed since Phase 1) are the
  input surface. Testing is a CLI subcommand — `bookie caldav-test` —
  running the discovery chain (base URL → well-known/principal →
  calendar-home → calendar list) and reporting **step-level results**,
  per CAL-01 and the ROADMAP success criterion. Precedent: `bookie
  hash-password` (D-02). The web "test button" materializes in the Phase 6
  dashboard over the same chain; no new auth surface is built in Phase 2
  (AUTH-01/02 are Phase 6).
- **D-11 (default after timeout):** Credentials are seeded config → DB at
  boot: `[[caldav]]` entries upsert into `calendar_connections` /
  `calendars` (same config-seeding pattern as Phase 1 event types).
  `password_bytes` stores the SecretString bytes **unencrypted** for now —
  the interim posture REQUIREMENTS already defines (opaque byte columns +
  DB file 0600 + never logged, SEC-04). Real encrypted-at-rest stays
  deferred to V2-07; the migration-0004 comment's "Phase 2 crypto layer"
  is read as forward-compat wording, not a Phase 2 commitment. Phase 6
  dashboard CRUD takes over writing.

### Calendar selection
- **D-12 (default after timeout):** All calendars of enabled connections
  count as busy by default (`check_busy = 1`); a config exclusion list
  drops unwanted calendars (e.g. "Holidays", shared read-only calendars).
  Per-calendar toggling UI lands in Phase 6.

### Failure semantics
- **D-13 (default after timeout):** Strict global fail-closed: if any
  enabled calendar is unreachable **and** its busy-cache TTL has expired,
  the page offers zero slots (never a possibly-clashing slot). Fresh cache
  absorbs transient provider outages. The page distinguishes the three
  BOOK-06 states: calendar-unreachable vs fully-booked vs rules-exclude.

### UI design reference
- **D-14 (user locked 2026-12-14):** Phase 2 UI takes the Kairntech booking
  site (meeting.kairntech.com, analyzed live 2026-12-14) as its design
  reference: the three BOOK-06 no-slot states follow its production-validated
  patterns (distinct "calendar temporarily unavailable" state vs
  fully-booked vs rules-exclude; 409 → reload on conflict). Stack unchanged:
  askama server-rendered + htmx (D-03/D-06) — no SPA rewrite. Contract:
  `02-UI-SPEC.md`.

### Carried forward (locked earlier, not re-discussed)
- Google = bridge-only (CAL-07 / D-01-era decision): vdirsyncer/DavX5
  bridge, stated up front in README, no XOAUTH2 in v1.
- Time model D-07/D-08 (Phase 1): slot grid in host zone wall-clock, DST
  gap/ambiguous excluded; busy intervals anchored/compared in UTC.
- Pure availability engine seam (ARCHITECTURE Pattern 1): busy intervals
  feed `compute_slots()` — no I/O inside the engine.

### Claude's Discretion
- **Busy cache freshness (area presented, not selected):** research D2
  recommendation carried forward — calrs-style cache-with-staleness: TTL'd
  `busy_cache` rows, refresh-on-stale at pageview, live re-check of the
  exact target window inside the Phase 3 claim path. TTL defaults chosen
  during planning (iCloud ~1 req/s constraint respected).
- **No-slots UX rendering:** locked as D-14 (user, 2026-12-14) — Kairntech
  booking site as design reference; contract in `02-UI-SPEC.md`. No longer
  Claude's discretion.
- SSRF guard shape (SEC-02): private ranges blocked by default, explicit
  opt-in flag for LAN calendars — parameter names/layout at planning.
- RRULE expansion details (DTSTART-anchored, EXDATE value-form matching,
  occurrence caps) per PITFALLS.md — researcher/planner own the specifics.
- Infomaniak added to the provider interop matrix + manual test checklist
  (standard CalDAV at sync.infomaniak.com, app passwords via
  config.infomaniak.com — BOOKING-FLOW-REFERENCE.md §3a).

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Project planning
- `.planning/PROJECT.md` — constraints (CalDAV-only, single binary, MIT), Key Decisions (Google bridge-only CAL-07, vertical MVP)
- `.planning/REQUIREMENTS.md` — CAL-01/02/03/07, AVAIL-02/04, BOOK-06, SEC-02/04 + Notes (fail-closed rule, arbiter)
- `.planning/ROADMAP.md` §"Phase 2" — goal, 5 success criteria, Mode: mvp
- `.planning/phases/01-walking-skeleton-end-to-end-booking/01-CONTEXT.md` — D-01 (config layout), D-02 (CLI), D-07/D-08 (time policy), D-09 (video)

### Research (phase-relevant sections)
- `.planning/research/ARCHITECTURE.md` — CalendarProvider trait seam, busy-cache Pattern 3, fail-closed semantics, folder sketch
- `.planning/research/PITFALLS.md` — Pitfalls 4 (free-busy-query variance), 5 (Google auth), 6 (rate limits), 8 (recurrence expansion on read), 11 (discovery/proxy traps) *(numbering corrected 2026-12-14 — research §9 C9)*
- `.planning/research/STACK.md` — reqwest 0.13 (rustls), quick-xml 0.42, icalendar 0.17 (+chrono-tz, +recurrence features), wiremock 0.6.5
- `.planning/research/BOOKING-FLOW-REFERENCE.md` — §3a Infomaniak CalDAV facts (sync.infomaniak.com, app passwords), §2/§4 production patterns (503/409 handling), §5 phase mapping

### Protocol / external
- RFC 4791 (CalDAV: calendar-query, free-busy-query, sync-collection), RFC 6764 (well-known DAV discovery), RFC 5545 (RRULE/EXDATE/RECURRENCE-ID/TRANSP semantics)
- Infomaniak FAQ — kSuite CalDAV manual sync (provider-matrix entry)

No SPEC.md exists for this phase.

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `src/calendar/mod.rs` — `CalendarProvider` trait (`busy_intervals(from, to) -> Vec<Interval>`) + fail-closed doc contract + `NoopProvider` stub; Phase 2 replaces the stub with a real CalDAV impl. **Correction (research §9 C5, 2026-12-14):** the seam stays but the signature MUST evolve — `Vec<Interval>` has no error/health channel, so BOOK-06's three states and D-13 fail-closed are not expressible; research §4.3 proposes `Result<BusyRead, ProviderError>`
- `src/availability/` — pure engine (engine.rs, rules.rs, tz.rs): weekly-hours grid, DST-safe wall-clock math; busy intervals plug in without reshaping
- `src/config.rs` — `CaldavSection { url, username, password: SecretString }` already parsed (Vec = multi-connection ready), env overrides `BOOKIE__CALDAV__*`
- `src/secrets.rs` — `SecretString` Debug/Display-safe newtype (SEC-04 logging guarantee)
- `migrations/0004_calendar.sql` — `calendar_connections` (password_bytes BLOB opaque, discovered_home, enabled, last_sync_at, last_error), `calendars` (check_busy flag), `busy_cache` (range + intervals_json) — schema-ready since Phase 1
- Rate limiter (SEC-03, Phase 1) already guards public routes

### Established Patterns
- Config-seeding at boot (Phase 1 event types → DB): D-11 extends the same pattern to CalDAV connections
- Pure engine with injected clock, no I/O imports — busy fetching lives in the provider layer
- CLI subcommands (`serve`, `hash-password`): D-10's `caldav-test` follows the precedent
- askama + htmx day-strip UI: BOOK-06 states render into the existing slot page

### Integration Points
- Boot sequence: config load → DB open (WAL) → migrations → **CalDAV provider wiring (replaces NoopProvider)** → scheduler stub → router
- Slot page render path: provider.busy_intervals() → engine → day strip (three BOOK-06 states)
- Test harness: wiremock fixtures for REPORT/PROPFIND chains + local Radicale for manual interop checks

</code_context>

<specifics>
## Specific Ideas

- Kairntech production reference: flat UTC slot list + client-side grouping, 503 "calendar temporarily unavailable" distinct from "no slots", 409 → reload — confirms the fail-closed UX vocabulary (BOOKING-FLOW-REFERENCE.md).
- Infomaniak as first-class documented provider (Swiss self-hosting audience): CalDAV at sync.infomaniak.com with application passwords from config.infomaniak.com — no provider-specific code.
- "Copy one file, run anywhere" stays intact: no new runtime deps beyond the researched crates; rustls-only TLS.

</specifics>

<deferred>
## Deferred Ideas

- kMeet video preset (zero-API room URLs) — backlog 999.1, captured 2026-12-14 (BOOKING-FLOW-REFERENCE.md §3b)
- Per-calendar busy toggling UI — Phase 6 dashboard
- Encrypted-at-rest credentials (real crypto layer) — V2-07
- Web "test button" for CalDAV connections — Phase 6 dashboard over the same discovery chain

</deferred>

---

*Phase: 2-Real Availability — CalDAV Busy Read + Rules Engine*
*Context gathered: 2026-12-14 (defaults applied after clarify timeout; user may override before or during planning)*