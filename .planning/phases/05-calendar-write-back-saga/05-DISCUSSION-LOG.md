# Phase 5: Calendar Write-Back Saga — Discussion Log

**Date:** 2026-12-17
**Mode:** YOLO (standing user directive from the phase-4 handoff: "Go yolo → autonomous mode for Phases 4→7 + lifecycle"). Grey-area decisions taken by the orchestrator with logged defaults; user can veto any of them and the phase gets re-planned.

---

## Gate 1 — discuss-phase

**Skipped (yolo).** No interactive discuss session. CONTEXT written directly by the orchestrator from ROADMAP Phase 5 + REQUIREMENTS CAL-04/05/06 + Phase-4 closeout scout (migrations 0002/0003/0004/0005, caldav.rs read-only provider, outbox machinery, drain).

Defaults applied (all logged in 05-CONTEXT.md §Implementation Decisions):
- **D-27** href/etag as nullable columns on `bookings` (migration 0009) — 1:1 with the booking, no new table.
- **D-28** write-back calendar selection via `[calendar] write_to` config matcher over discovered calendars (exclude_calendars precedent); 0 or >1 matches → disabled-for-boot, booking never blocked.
- **D-29** saga reuses `email_outbox` + drain claim/backoff/dead machinery with new kinds `calendar_create/update/delete` — migration 0003's header explicitly anticipated CalDAV side effects.
- **D-30** UID `bookie-{booking_id}@bookie`; VEVENT reuses src/ics.rs conventions (TZID, no Z); RFC 5545 escaping of attendee/notes values.
- **D-31** CAL-05 verbatim ETag discipline locked by requirements (not a grey area): INM:* create, If-Match update, 412 → re-read + one in-pass retry then backoff, 404-on-delete = success.
- **D-32** reconciliation on the existing 60 s tick infrastructure, counter-gated (~hourly), DETECTION-ONLY (auto-delete deferred — destructive, Phase 6+ dashboard confirmation).
- **D-33** failed write never touches booking status; retry + sanitized last_error; dashboard surface deferred to Phase 6.

## Gate 2 — research

**Skipped.** The stack is pinned (STACK.md): hand-rolled CalDAV over reqwest + quick-xml is already the established pattern (Phase 2 PROPFIND/REPORT machinery in src/calendar/caldav.rs with wiremock fixtures). No new crate needed for PUT/DELETE (reqwest custom methods, Method::from_bytes precedent). CAL-07 locked: no XOAUTH2/native Google APIs in v1.

## Gate 3 — UI design contract (UI-SPEC)

**Skipped.** No user-facing UI in this phase (dashboard warning surface is explicitly Phase 6). The only "visible state" is the outbox row + logs + reconciliation store, consumed later.

## Gate 4 — integration UAT

**Deferred to the phase verify step**, per the standing yolo pattern (phases 3-4): execution-based verifier after the last wave, live proofs where feasible (local fake CalDAV server via wiremock/python for PUT/DELETE/412 flows; live-credential tests env-gated and skip honestly per the CAL-07 bridge-only decision).

## Gate 5 — security (ASVS L1 threat model)

**ON** (same posture as Phase 4, yolo). Security requirements embedded in 05-CONTEXT.md: credential secrecy (password_bytes opaque, no header logging), SSRF (writer URLs only from discovered calendars), VEVENT injection (RFC 5545 escaping), verbatim ETag handling, PII minimization in reconciliation warnings. Code-review agent briefed with the same five invariants.

## Tooling notes (2026-12-17)

- `state.discard-test-context` verb: NOT in native registry and the gsd-tools.cjs fallback fails. No stale-context risk here (planner dispatched fresh via delegate_task, no inherited session). Noted for the GSD tooling backlog — do not block on it.