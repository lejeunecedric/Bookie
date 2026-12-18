# Phase 6: Host Dashboard & Admin Auth - Discussion Log

**Date:** 2026-12-18
**Mode:** yolo / autonomous; no interactive user selections

## Scope and prior decisions

Read ROADMAP.md Phase 6, REQUIREMENTS.md AUTH/DASH/SEC/V2 sections, PROJECT.md, STATE.md, the existing Axum/SQLx/Askama implementation and prior Phase 1–5 context. The phase boundary is limited to single-host admin authentication, dashboard CRUD, booking administration and availability troubleshooting. No new public booking capability, SSO, multi-user system or proprietary calendar API was introduced.

## Auto-selected decisions

The following reversible implementation decisions were selected by the orchestrator as yolo defaults. They are recorded in 06-CONTEXT.md as D-51 through D-65 and the user may override them later.

1. **Authentication:** existing config Argon2id hash only; no account system or OIDC.
2. **Sessions:** opaque random tokens, hashed server-side, 8-hour expiry, HttpOnly/Secure/SameSite=Strict cookie, server-side logout invalidation.
3. **Login protection:** dedicated per-IP rate limit with non-enumerating failure responses.
4. **Mutations:** authenticated dashboard route group plus per-session CSRF tokens; public visitor token actions remain separate.
5. **CRUD:** reuse existing scheduling tables/domain rules; add only sessions, CSRF and email-template persistence.
6. **Calendar credentials:** write-only in UI; blank password edit retains the existing secret; SSRF rules remain enforced.
7. **Email templates:** five existing kinds, allowlisted placeholders, safe embedded fallback and existing PII whitelist.
8. **Bookings:** list status/sync warnings and cancel through the existing booking/outbox/saga path with POST + CSRF.
9. **Troubleshooter:** fixed engine reason codes plus calendar-unreachable diagnostics; no inference from template copy.
10. **UI:** existing Askama/HTMX/embedded CSS, no external assets or JavaScript framework.
11. **Verification:** behavior-first TDD, deterministic concurrency tests, real router flows, full Rust gate and code review; no visual/browser UAT claim without running a browser.

## Research and UI gates

Research is enabled for this new authentication/session surface. UI-SPEC is required because this phase adds a genuinely new dashboard frontend. Both are dispatched autonomously; no user question was presented. Planning artifacts and all commits remain under orchestrator control.

## Scope guard

No scope-creep items were accepted. Deferred ideas remain recorded in CONTEXT.md.
