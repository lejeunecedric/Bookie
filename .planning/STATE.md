---
gsd_state_version: 1.0
milestone: v1.0
milestone_name: milestone
status: complete
stopped_at: "Lot REQ-A1..A3 validé par l'utilisateur sur son environnement de staging (2026-12-29) — branche poussée, PR#1 draft ; gate fmt+clippy clean, 589/590 tests (1 échec préexistant) ; en attente de décision merge/release"
last_updated: "2026-12-29T19:33:57Z"
last_activity: 2026-12-29 -- Validation staging utilisateur du lot REQ-A1..A3 (revue navigateur OK) ; branche `vibe/admin-availability-46de14` poussée, PR#1 draft ; hygiène docs (généralisation des références de machines locales) commit f56b730.
progress:
  total_phases: 8
  completed_phases: 8
  total_plans: 35
  completed_plans: 35
  percent: 100
---

# Project State

## Project Reference

See: .planning/PROJECT.md (updated 2026-11-20)

**Core value:** A visitor can book a real slot that respects the host's actual calendar (via CalDAV) and the event appears on the host's calendar — deployed by copying one binary to any machine.
**Current focus:** Milestone v1.0 complete (with documented reservations) — post-v1.0 quick lots shipped through v0.2.1 + cb49dbe; next dev target: REQ-A1..A3 admin availability redesign (plan to rebase on main).

## Current Position

Phase: 7 — Complete (milestone v1.0)
Post-v1.0: quick lots shipped on main through `cb49dbe` (2026-12-29) — i18n FR/EN/DE/ES + branding + username auth (1b41664, v0.2.0), calendar.ics/CalDAV secret fixes (fd5eae6/91724e2, v0.2.1), footer + centered language selector (582c8a4/1574d43), confirmation email note removal (cb49dbe).
Status: Milestone v1.0 complete with reservations — see `.planning/v1.0-MILESTONE-REVIEW.md` (2026-12-29).
Last activity: 2026-12-29 -- REQ-A1..A3 lot validated by the user on their staging environment (browser review done); branch `vibe/admin-availability-46de14` pushed, PR#1 draft open. Awaiting merge/release decision.

Progress: [██████████] 100%

## Performance Metrics

**Velocity:**

- Total plans completed: 35
- Average duration: - min
- Total execution time: 0.0 hours

**By Phase:**

| Phase | Plans | Total | Avg/Plan |
|-------|-------|-------|----------|
| 1 | 4 | - | - |
| 2 | 6 | - | - |
| 999.1 | 2 | - | - |
| 3 | 3 | - | - |
| 4 | 7 | - | - |
| 5 | 8 | - | - |
| 6 | 4 | - | - |
| 7 | 1 | - | - |

**Recent Trend:**

- Last 5 plans: -
- Trend: -

*Updated after each plan completion*

## Accumulated Context

### Decisions

Decisions are logged in PROJECT.md Key Decisions table.
Recent decisions affecting current work:

- [Roadmap]: MVP mode — every phase is a vertical slice; Phase 1 is a calendar-blind walking skeleton with the FULL v1 schema (partial unique index + outbox/token tables) from day one.
- [Roadmap]: Time model (local wall-clock + IANA zone, DST gap/ambiguity exclusion) locked in Phase 1 before any slot logic.
- [Roadmap]: CAL-07 decided — Google is bridge-only (vdirsyncer/DavX5), no XOAUTH2 in v1.
- [Roadmap]: Write-back (Phase 5) deliberately lands after the outbox (Phase 4) — the compensation path is the outbox.
- [Roadmap]: Event types/availability seeded via config in Phases 1–2; dashboard CRUD (DASH-01) lands in Phase 6.
- [Phase 7]: /healthz is unauthenticated and outside the rate limiter (D-69) — infrastructure probes carry no credentials and must never be throttled.
- [Phase 7]: DB-writable check is read-only via BEGIN IMMEDIATE/ROLLBACK (D-71) — proves writability without mutating rows.
- [Phase 7]: webpki-roots wired via use_preconfigured_tls (D-67) — HTTPS works in FROM scratch with zero system certs.
- [Quick 20261219]: Secure cookie flag follows `server.base_url` scheme — hardcoded `Secure` silently broke admin login on the default plain-HTTP bind (browsers drop Secure cookies over http://).
- [Cleanup 2026-12-29]: Lots 261225-7k2 (admin template defaults), booking-refresh-and-404-link (REQ-B1/B2) and header-language-selector (REQ-HL-01..04) are delivered on main (1b41664 + follow-ups); their SUMMARYs were written a posteriori from code inspection and git history — tests NOT re-run during the cleanup.
- [Cleanup 2026-12-29]: Versioning inconsistency flagged — milestone named « v1.0 » while release tags run v0.1.0 → v0.2.1; user decision required before any v1.0 tag (see `.planning/v1.0-MILESTONE-REVIEW.md`).

### Pending Todos

- REQ-A1..A3 admin availability redesign: IMPLEMENTED and **validated on the user's staging environment 2026-12-29** (browser review done); branch pushed, PR#1 draft — awaiting merge + release decision (versioning question open). Plan was rebased from `feature/messages-langues` (that branch remains unmerged: 2 docs commits, base 1b41664).
- Verify musl cross-build on a host with musl-tools installed (scripts/build-static.sh).
- Verify docker build/run on a docker-enabled host (Dockerfile).
- Optional: live Radicale/provider interop proof (manual checklist docs/MANUAL-TEST-CHECKLIST.md).
- caldav-secret-protection lot: security review and CI/CD integration still open per `.planning/quick/caldav-secret-protection/VERIFICATION.md`.
- Remaining localization: email templates + some validations/diagnostics (limits documented in `quick/header-language-selector/VERIFICATION.md`).
- Versioning decision: milestone « v1.0 » vs release tags v0.2.x (see review doc).

### Blockers/Concerns

- Phase 7: musl cross-build NOT verified — `x86_64-linux-musl-gcc` and `aarch64-linux-musl-gcc` not found; no root to install musl-tools. Build script provided.
- Phase 7: docker build/run NOT verified — docker binary absent from environment. Dockerfile statically reviewed only.
- Phase 2/5: live-provider manual testing (iCloud/Fastmail/Google bridge) cannot be fully automated — needs a documented manual checklist as exit criterion.
- Branch `feature/messages-langues` is unmerged and based on 1b41664 (behind main); unpublished local work may exist on the dev machine (dedicated worktree) — NOT visible from a fresh GitHub clone; do not assume it is on GitHub.

## Deferred Items

Items acknowledged and carried forward from previous milestone close:

| Category | Item | Status | Deferred At |
|----------|------|--------|-------------|
| Verification | musl static binary build | Pending — needs musl-gcc host | 2026-12-19 |
| Verification | docker build/run | Pending — needs docker host | 2026-12-19 |
| Verification | live Radicale/provider interop | Pending — manual checklist | 2026-12-16 |
| Security | caldav-secret-protection lot review + CI/CD | Open per its VERIFICATION.md | 2026-12-29 |
| Versioning | milestone « v1.0 » vs tags v0.2.x alignment | User decision required | 2026-12-29 |

## Session Continuity

Last session: 2026-12-29
Stopped at: REQ-A1..A3 lot validated on staging by the user (2026-12-29) — branch pushed, PR#1 draft; gate fmt+clippy clean, 589/590 tests (1 pre-existing env failure); no deployment by the agent.
Resume file: `.planning/quick/availability-day-checkboxes-and-date-blocks/SUMMARY.md`
Next: user choice — (1) mark PR#1 ready and/or merge, then release decision (tag — versioning question open, explicit approval required), (2) musl/docker verification on an equipped host, (3) formal milestone close-out only after the versioning decision and on explicit request.
