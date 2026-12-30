---
gsd_state_version: 1.0
milestone: v1.0
milestone_name: milestone
status: needs_verification
stopped_at: "Phase 8 SMTP : déploiement staging et test réel reçu sur instance séparée prouvés ; verdict human_needed pour cleanup/restart, validations publiques et panic post-commit ; branche de handoff en préparation"
last_updated: "2026-12-30T23:39:01Z"
last_activity: 2026-12-30 -- Phase 8 SMTP : gate 685 tests verts, déploiement musl staging, import legacy réel non vérifié puis test admin réel avec réception utilisateur sur instance séparée. Clé root 0600/credential observée et scans DB/WAL/SHM/journal/HTML sans plaintext. Runbook sanitisé ajouté ; cleanup/restart, validations publiques et panic restent ouverts."
progress:
  total_phases: 10
  completed_phases: 9
  total_plans: 37
  completed_plans: 36
  percent: 97
---

# Project State

## Project Reference

See: .planning/PROJECT.md (updated 2026-11-20)

**Core value:** A visitor can book a real slot that respects the host's actual calendar (via CalDAV) and the event appears on the host's calendar — deployed by copying one binary to any machine.
**Current focus:** Phase 8 (SMTP Configuration Page in Admin, MAIL-06) has a green automated gate and real staging import/test-send evidence on a separate disposable instance, but remains **human_needed** for cleanup/restart persistence, public-instance checks and actual post-commit panic coverage. Handoff branch/runbook: `phase8-smtp-staging` and `../docs/STAGING-PHASE8-RUNBOOK.md`. After closure: measured modularisation/build review, then planned Phases 9–12.

## Current Position

Phase: 8 — **Human needed** (SMTP Configuration Page in Admin ; PLAN.md approved 2026-12-29, tasks 08-01 through 08-07 implemented, full automated gate and final artifacts complete). Real legacy import and admin test-send with confirmed receipt passed on a separate staging instance; target key/credential was observed. Cleanup/restart persistence, public-instance checks and actual post-commit panic remain open. Phase 7.1 remains complete (issue #2 resolved, PR#5 merged 2026-12-29).
Post-v1.0: quick lots shipped on main through `cb49dbe` (2026-12-29) — i18n FR/EN/DE/ES + branding + username auth (1b41664, v0.2.0), calendar.ics/CalDAV secret fixes (fd5eae6/91724e2, v0.2.1), footer + centered language selector (582c8a4/1574d43), confirmation email note removal (cb49dbe).
Status: Milestone v1.0 complete with reservations — see `.planning/v1.0-MILESTONE-REVIEW.md` (2026-12-29). Phase 8 must not be marked complete while its human evidence is missing.
Last activity: 2026-12-30 -- Phase 8 staging deployment, real legacy import and real admin test-send with user-confirmed receipt passed on a separate instance. Key/credential and secret scans passed. SUMMARY.md and VERIFICATION.md record remaining `human_needed` work; sanitized handoff runbook added.

Progress: [█████████░] 97%

## Performance Metrics

**Velocity:**

- Total plans completed: 36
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
| 7.1 | 1 | - | - |
| 8 | 1 | - | - |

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
- [Roadmap]: CAL-07 revised 2026-12-29 — Bookie remains CalDAV-only with no native Google/Microsoft APIs; user-managed bridges are presented in README « Calendar connection » before Quick start, while the provider guide retains detailed Google bridge-only/no-XOAUTH2 guidance. User explicitly kept the new README wording.
- [Roadmap]: Write-back (Phase 5) deliberately lands after the outbox (Phase 4) — the compensation path is the outbox.
- [Roadmap]: Event types/availability seeded via config in Phases 1–2; dashboard CRUD (DASH-01) lands in Phase 6.
- [Phase 7]: /healthz is unauthenticated and outside the rate limiter (D-69) — infrastructure probes carry no credentials and must never be throttled.
- [Phase 7]: DB-writable check is read-only via BEGIN IMMEDIATE/ROLLBACK (D-71) — proves writability without mutating rows.
- [Phase 7]: webpki-roots wired via use_preconfigured_tls (D-67) — HTTPS works in FROM scratch with zero system certs.
- [Quick 20261219]: Secure cookie flag follows `server.base_url` scheme — hardcoded `Secure` silently broke admin login on the default plain-HTTP bind (browsers drop Secure cookies over http://).
- [Cleanup 2026-12-29]: Lots 261225-7k2 (admin template defaults), booking-refresh-and-404-link (REQ-B1/B2) and header-language-selector (REQ-HL-01..04) are delivered on main (1b41664 + follow-ups); their SUMMARYs were written a posteriori from code inspection and git history — tests NOT re-run during the cleanup.
- [Phase 7.1 — 2026-12-29]: D1 admin data wins over config (config seeding bootstrap-only: migration 0014 `app_meta` + `config_seeded` flag, fail-safe, existing installations marked without reseeding); D2 inheritance kept (event without own weekly rules inherits global hours); D3 `blocked` > `custom` at any scope, then event > global at equal kind — single merge point shared by display, submission and troubleshooter. Implemented and verified in PR#5 (8 new tests in `tests/availability_hardening.rs`, gate 597 passed / 1 pre-existing failure).
- [Cleanup 2026-12-29]: Versioning inconsistency flagged — milestone named « v1.0 » while release tags run v0.1.0 → v0.2.1; user decision required before any v1.0 tag (see `.planning/v1.0-MILESTONE-REVIEW.md`).

### Pending Todos

- **Revue modularisation et recompilations** — lot quick `modularisation-compilation` planifié le 2026-12-29 : mesurer les builds et comparer modules/cibles/workspace avant tout refactor ; voir `.planning/quick/modularisation-compilation/PLAN.md`.
- **Phase 8 (SMTP Configuration Page in Admin, MAIL-06)** — implémentation et gate **685 passed / 0 failed / 0 ignored** terminés. Déploiement staging, import legacy réel et test admin avec réception utilisateur **PASS sur instance séparée** ; clé `root:root 0600`/credential et scans sans plaintext observés. Verdict **`human_needed`** : cleanup/restart anti-réimport, validations publiques, effacements/quotas réels et panic post-commit restent ouverts. Preuves dans `.planning/phases/08-smtp-configuration-page-in-admin/VERIFICATION.md` et procédure dans `../docs/STAGING-PHASE8-RUNBOOK.md`.
- REQ-A1..A3 admin availability redesign: mergé via PR#1 (5853b53, 2026-12-29), validé sur staging, durci par la phase 7.1 (PR#5) — **ne bloque plus aucune release**. Plan rebasé depuis `feature/messages-langues` (branche toujours non fusionnée : 2 commits docs, base 1b41664).
- Verify musl cross-build on a host with musl-tools installed (scripts/build-static.sh).
- Verify docker build/run on a docker-enabled host (Dockerfile).
- Optional: live Radicale/provider interop proof (manual checklist docs/MANUAL-TEST-CHECKLIST.md).
- caldav-secret-protection lot: security review and CI/CD integration still open per `.planning/quick/caldav-secret-protection/VERIFICATION.md`.
- Remaining localization: email templates + some validations/diagnostics (limits documented in `quick/header-language-selector/VERIFICATION.md`).
- Versioning decision: milestone « v1.0 » vs release tags v0.2.x (see review doc).

### Blockers/Concerns

- Phase 8: real import/test-send passed on a separate staging instance and key/credential observation passed, but cleanup/restart persistence, public-instance checks and actual post-commit/pre-swap panic remain open. Destructive clears, DB restores and cleanup require separate explicit approval; secrets stay out of artifacts.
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

Last session: 2026-12-30
Stopped at: Phase 8 automated gate and real staging import/test-send on a separate instance are proven; verdict remains `human_needed` for cleanup/restart persistence, public-instance checks and actual post-commit panic coverage. Handoff branch `phase8-smtp-staging` carries the sanitized runbook.
Resume files: `../docs/STAGING-PHASE8-RUNBOOK.md`, `.planning/phases/08-smtp-configuration-page-in-admin/{CONTEXT,PLAN,SWARM,SUMMARY,VERIFICATION}.md` and `.planning/quick/modularisation-compilation/PLAN.md`
Next: follow the runbook for legacy cleanup + restart anti-reimport, public test-save/failure preservation, explicitly approved clears and real outbox quotas. Decide how to close the actual panic post-commit evidence gap. After Phase 8 closure, start the measured modularisation/build review. Other options — release/versioning decision (explicit approval required), or musl/docker verification on an equipped host.
