# Phase 4 Discussion Log — Email & Durable Outbox

**Date:** 2026-12-17
**Mode:** yolo (autonomous, per standing "Go yolo" directive over phases 4→7). No interactive gates run; every choice below is an orchestrator default, applied reversibly and logged for audit. **User Selections: none** — all decisions are Claude-recommended defaults the user can override.

## Gates

| Gate | Decision | Rationale |
|------|----------|-----------|
| Research | **Skipped** | STACK.md already pins the new surface: lettre 0.11 `tokio1-rustls-tls` (native-tls forbidden — musl), tokio `interval`+SQL over tokio-cron-scheduler, askama/rust-embed convention. No protocol discovery needed. Precedent: Phases 2–3 planned from STACK.md without a phase RESEARCH.md. |
| UI-SPEC | **Skipped** (false positive) | Phase ships no web UI. Keyword grep hits on "template"/"page" via the emailed confirmation links, but email HTML is server-rendered content, not a frontend surface. All UI-affecting links already shipped in Phase 3 (D-16). |
| Security | **ON** (default) | Threat-model requirement injected into CONTEXT.md and mandated in every plan: CRON_SECRET handling, SMTP credential secrecy, PII minimization, cron-endpoint abuse. ASVS L1, block-on-high. |
| Pattern mapper | **Skipped** | No prior `NN-PATTERNS.md` exists (Phase 3 shipped none), but CONTEXT.md carries file:line canonical refs for every touched surface (db, config, http, migrations, main.rs), and the only genuinely new surface — lettre SMTP — has no in-repo analog a mapper could find. Mapper would duplicate CONTEXT. |
| Nyquist/VALIDATION | N/A | `nyquist_validation_enabled: false` on this install. |

## Decisions applied as defaults (yolo)

- **D-20** askama email templates + `[email]` config section (per-type enable flags, optional on-disk override dir); reuse `src/ics.rs` for the .ics attachment; single emission path via `issue_pair` + `confirm_secret` (PD-27).
- **D-21** kind vocabulary confirmation / reminder_24h / reminder_1h / cancellation / reschedule; migration 0008 adds partial unique index on (booking_id, kind) for one-shot kinds; `kind` needs no rebuild (free TEXT in 0003).
- **D-22** no-double-send semantics: status CHECK widened to include `sending` via 12-step rebuild (0006 precedent); claim-before-send; boot orphans `sending` → `dead` (visible loss, never silent double-send).
- **D-23** exponential backoff 1m/5m/15m/1h/4h, dead after 5 attempts (constants = planner discretion).
- **D-24** visitor is affected party for all types; optional `[host] notify_email` gets cancellation/reschedule notices when set.
- **D-25** single `tokio::time::interval` tick (30–120 s, planner discretion) spawned in `serve()`; `POST /api/cron/run` gated by required CRON_SECRET (constant-time compare, never logged, 503 when unset).
- **D-26** lettre 0.11 `tokio1-rustls-tls`; reuse existing inert `SmtpSection`; :587 STARTTLS.

## Reasoning-effort note (session 2026-12-17)

Per the Phase-3 tempo analysis: devo config already carries `reasoning_effort: "medium"` (children inherit). Graduated per-agent tiers are not available on this install (no model_map delegation backend), so the mitigation is executor-side loop discipline instead: window-read rule, ~2 tasks/plan cap, commit-per-task, and LiteLLM monitoring (output median < 120 tokens or > 400 req/h ⇒ loop, stop the child).

## Plan-checker pass (2026-12-17)

Verdict ISSUES_FOUND — 0 BLOCKERs, 4 WARNINGs, 1 INFO. All fixed inline by the orchestrator (no revision child, per skill rule):
- **PC-01 (04-02):** form_action default was specified as bare `/book` — real template hardcodes the full `/h/{host}/{event}/book` path (booking_panel.html:8) and no test parses the action attribute. Fixed: plan now demands the full path + two regression tests pinning the rendered action/hx-post; corrected the false "walking_skeleton byte-comparisons" claim (assertions are contains-based).
- **PC-02 (04-02):** `src/booking/tokens.rs` (verify_token read-side peek per 03-03 spec) missing from files_modified — added.
- **PC-03 (04-04):** `src/db/outbox.rs` (executor-generic variant, in-scope per Task 1 read_first) missing from files_modified — added.
- **COV-01:** BOOK-04 traceability hole — the reschedule MOVE flow (Phase 3 criterion 2) was never executed (03-03-SUMMARY known gap; reschedule link 404s, confirmed by checker with file:line evidence). Absorption into 04-02 ruled a record gap, not scope creep. Fixed: BOOK-04 added to 04-02 requirements frontmatter + ROADMAP Phase 4 requirements + "Superseded contracts" note; REQUIREMENTS.md traceability re-traced BOOK-04 → Phase 4.
- **AC-01 (04-06):** loose `grep "mail"` AC (false-positives on `email` substrings) — tightened to `mail:`.

## Next action

Coverage gates → `state.planned-phase` → commit plans → execute waves (W1: 04-01 + 04-02 sequential, shared tree).