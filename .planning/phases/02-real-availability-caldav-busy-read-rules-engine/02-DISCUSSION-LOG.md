# Phase 2: Real Availability — CalDAV Busy Read + Rules Engine - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-14
**Phase:** 2-Real Availability — CalDAV Busy Read + Rules Engine
**Areas discussed:** Connexion CalDAV & « test button » (selected); Fraîcheur du busy cache + UX « aucun créneau » (presented, not selected → handled as defaults under Claude's discretion)

---

## Area selection

The user selected one area via the multi-select form: **"Connexion CalDAV &
« test button »"**. The two remaining areas (busy-cache freshness, no-slots
UX) were presented but not selected.

## Connexion CalDAV & test button

A 4-question deep-dive form was presented (2026-12-14):

| Question | Options | Selected |
|----------|---------|----------|
| Q1 — Connection/test surface | CLI `bookie caldav-test` (recommended) / minimal web page / Claude decides | — (form timed out) |
| Q2 — Credential storage & encryption | Config→DB seeding at boot with deferred encryption (recommended) / encrypt now (XChaCha20-Poly1305, env master key) / config-only | — (form timed out) |
| Q3 — Which calendars count as busy | All + config exclusion list (recommended) / explicit opt-in list / Claude decides | — (form timed out) |
| Q4 — Failure semantics | Strict global fail-closed (recommended) / per-calendar degradation | — (form timed out) |

**User's choice:** none — the clarify form timed out unanswered (2026-12-14).
**Notes:** Following the Phase 1 precedent (same timeout pattern, defaults
later locked by the user at the plan-phase gate), Claude-recommended defaults
were applied and are marked as such in CONTEXT.md. The user may override any
of D-10…D-13 before or during planning.

Key rationale recorded for each default:
- **D-10:** Dashboard auth is Phase 6 (AUTH-01/02) — a credentials web page
  in Phase 2 would either pull that work forward or expose an unauthenticated
  form. CLI follows the `bookie hash-password` precedent (D-02); CAL-01's
  step-level test is fully satisfiable from the CLI.
- **D-11:** REQUIREMENTS V2-07 already defines the interim posture (opaque
  columns + 0600, encryption deferred); migration-0004's "Phase 2 crypto
  layer" comment read as forward-compat wording. Config→DB seeding matches
  the Phase 1 event-types pattern.
- **D-12:** `calendars.check_busy` flag exists since Phase 1; multi-connection
  config (Vec) already parsed. Exclusion list covers the "Holidays" case
  without per-calendar UI.
- **D-13:** "Never offer a clashing slot" is the stated product promise
  (REQUIREMENTS Notes: fail-closed rule); per-calendar degradation could
  silently offer slots conflicting with the blind calendar.

## Unselected areas (defaults under Claude's discretion)

- **Busy-cache freshness:** research D2 recommendation carried forward
  (calrs-style cache-with-staleness; TTL defaults at planning; iCloud
  ~1 req/s respected).
- **No-slots UX (BOOK-06):** three distinct states on the existing
  day-strip page; Kairntech production reference (BOOKING-FLOW-REFERENCE.md)
  confirms the banner-vs-empty-state vocabulary.

## Claude's Discretion

- SSRF guard parameter layout (SEC-02), RRULE expansion specifics (Pitfall 6),
  cache TTL values, Infomaniak matrix entry details.

## Deferred Ideas

- kMeet video preset — backlog 999.1 (captured 2026-12-14)
- Per-calendar busy toggling UI — Phase 6
- Encrypted-at-rest credentials — V2-07

---

## Correction note (2026-12-14, plan-phase gates)

At the plan-phase gates the user answered: (1) research gate → **research
first**; (2) UI gate → *"pour l'UI reprend celle du site checké aujourd'hui"*
(the Kairntech site analyzed 2026-12-14 becomes the UI design reference).
Recorded as **D-14** in CONTEXT.md (appended — ids stay stable) and
contracted in `02-UI-SPEC.md`; the former "No-slots UX rendering" discretion
item is superseded by the locked decision.

Interpretation note (user may veto): Kairntech grounds Phase 2's *state and
flow patterns* — the three BOOK-06 no-slot states and fail-closed semantics
(503-style "temporarily unavailable" vs "fully booked" vs "no availability").
A full visual overhaul of the Phase 1 page toward Kairntech's look is NOT
implied: the askama + htmx stack and the CloudMeet-derived identity
(D-03/D-06) remain. Any full redesign would be a separate scope decision.

---

## Research-pass corrections (2026-12-14)

The Phase 2 researcher (02-RESEARCH.md §9, corrections C1–C9) verified claims
against live code and crates on 2026-12-14. Applied to planning docs before
the planner spawns:

- 02-CONTEXT.md canonical refs: PITFALLS numbering fixed (6 = rate limits,
  8 = recurrence expansion — was swapped).
- 02-CONTEXT.md code context: the "behind the same trait" claim corrected —
  the CalendarProvider signature must evolve to carry an error/health
  channel (Result-style BusyRead) or BOOK-06/D-13 are not expressible;
  required deviation, research §4.3.
- STACK.md: reqwest feature string fixed (rustls-tls → rustls, verified
  against the 0.13.5 manifest; aws-lc-rs default crypto = musl risk,
  rustls-no-provider+ring escape hatch).
- Carried into the planner prompt (no doc edit): icalendar needs the
  `recurrence` feature (Cargo.toml:43 lacks it); busy_cache needs a
  uniqueness migration (0005) or delete-then-insert; Store::connect must set
  DB 0600 (SEC-04 gap, src/db/mod.rs:41-64); quick-xml 0.42 is a breaking
  String-Ergonomics release (Cow events, decoder() removed); SSRF guard =
  hand-rolled CIDR table (ipaddr crate dead, std predicates insufficient on
  rustc 1.99.1) or ipnetwork 0.21.1.
- No locked decision (D-10..D-14) was disproved.