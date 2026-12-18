# Phase 6 Research — Host Dashboard & Admin Auth

**Date:** 2026-12-18
**Sources:** `06-CONTEXT.md` (D-51…D-65) + ROADMAP.md Phase 6 section only. No source files read.
**Status:** Complete — sufficient context to plan without further research.

---

## 1. Minimal Architecture

Single protected dashboard router group mounted alongside the existing public router, sharing `AppState`. No new frontend stack — Askama + HTMX + embedded CSS only (D-61).

```
AppState
 ├── config [admin].password_hash   (Argon2id PHC, D-51)
 ├── SessionStore  (SQLite: sha256(token_hash), expiry, csrf_hash)
 ├── existing Store / booking service / availability engine / outbox / calendar saga
 └── routers
      ├── public router        (unchanged — tokenized visitor actions stay, D-54)
      └── dashboard router     (new — auth middleware + CSRF middleware, D-53/D-54)
              ├── GET  /admin/login, POST /admin/login, POST /admin/logout
              ├── CRUD /admin/event-types
              ├── CRUD /admin/availability (weekly rules + date overrides)
              ├── CRUD /admin/calendars        (password write-only, D-57)
              ├── CRUD /admin/templates        (5 kinds, allowlisted placeholders, D-58)
              ├── GET  /admin/bookings, POST /admin/bookings/{id}/cancel   (D-59)
              └── GET  /admin/troubleshoot     (engine reason codes, D-60)
```

Key constraints from decisions:
- **AuthN:** opaque random session token in `HttpOnly; Secure; SameSite=Strict; Path=/` cookie; only SHA-256 hash stored server-side; 8 h expiry; server-side invalidation on logout (D-52).
- **AuthZ:** single host — no roles, no user table. Dashboard route group is all-or-nothing behind the session middleware (D-53).
- **CSRF:** per-session random token, stored only as hash, required on every dashboard POST (D-54).
- **Reuse over parallel models:** dashboard writes hit the same SQLite tables the booking/availability/calendar/email paths read (D-55/D-56). Cancellation goes through the existing booking service + outbox/saga, never a direct status UPDATE (D-59).
- **Secrets:** CalDAV passwords write-only in all dashboard responses (D-57); no logging of passwords, tokens, or cookie values (D-53).

## 2. Migrations & Tests

**Migrations (new, additive only — D-55):**
| Migration | Purpose |
|-----------|---------|
| `00XX_sessions` | `sessions` table: `token_hash` (PK), `csrf_hash`, `created_at`, `expires_at`; index on `expires_at` for cleanup cadence |
| `00XX_email_templates` | per-kind HTML override rows (kind PK, body, updated_at); embedded Askama defaults remain fallback (D-58) |

No changes to existing booking/availability/calendar/outbox tables. Session cleanup cadence delegated to planning (D-65 discretion).

**Tests (behavior-first TDD, D-63):**
- Router-level: unauthenticated → 401 (API/fragment) / redirect (full page); cross-session CSRF → reject; logout invalidates; login rate-limit → 429 without account-existence leak (D-53/D-64).
- Auth: argon2 verify success/failure; session fixation rejected; expired session rejected.
- CRUD: each resource validated before persistence; deactivation preserves historical bookings and queued email rendering (D-56).
- Calendar connections: list/detail never serialize password; edit-without-password retains credential (D-57).
- Templates: unknown placeholder / malformed template rejected before save; invalid custom template falls back to embedded default with visible warning (D-58).
- Booking cancel: uses existing service/outbox path; historical row inspectable (D-59).
- Troubleshooter: each reason code (blocked day, outside hours, booking window, min notice, fully booked, calendar unreachable) returns machine code + host-readable explanation; provider error never presented as rule exclusion (D-60).
- Regression: existing public booking, CalDAV, outbox, calendar-saga suites unchanged and green (D-63).
- Race-sensitive admin mutations use deterministic DB transactions/interleavings, not sleeps (D-63).
- Finish: fmt, clippy (all targets, warnings denied), full tests, code review, phase verification (D-65).

## 3. Security Risks (ASVS L1 minimum, D-64)

| Risk | Mitigation (decision ref) |
|------|---------------------------|
| Authentication bypass | Full dashboard route group behind session middleware; router tests prove fail-closed (D-53, D-64) |
| Session theft / fixation | Opaque random tokens, hash-only storage, new token on login, `Secure; HttpOnly; SameSite=Strict` (D-52) |
| CSRF on mutations | Per-session hashed CSRF token required on every POST (D-54) |
| Login brute force | Dedicated per-IP fixed-window limiter, separate from public booking limiter; generic failures; success resets bucket (D-53) |
| Credential disclosure | CalDAV passwords write-only; secrets in opaque columns; no logging of secrets/tokens/cookies (D-53, D-57) |
| SSRF via CalDAV URL | Existing domain/config-boundary SSRF guard remains enforced (D-57) |
| Unsafe template substitution | Allowlisted placeholder vocabulary only; unknown/malformed rejected pre-save (D-58) |
| PII exposure | Existing PII whitelist retained; no visitor notes or extra attendee emails in rendering (D-58) |
| IDOR / cross-resource mutation | Single-host model + authenticated session on every dashboard route; automated cross-session tests (D-64) |
| Cancellation bypass | Dashboard cancel reuses existing booking service + outbox/saga path, CSRF-protected POST (D-59) |

## 4. Task Mapping — T1…T4 → Success Criteria

| Task | ROADMAP Success Criterion | Scope |
|------|---------------------------|-------|
| **T1** | **SC-1:** Host logs in with admin password from config (argon2 hash); hardened cookie flags; login rate-limited; logout invalidates session | Migrations (`sessions`), password verify, session issue/validate/destroy, cookie flags, login limiter, login/logout routes, auth + CSRF middleware, router fail-closed tests |
| **T2** | **SC-2:** Host CRUDs event types, availability rules + date overrides, calendar connections, and email templates from the dashboard (replacing config seeding) | Dashboard CRUD routes/templates for four resource groups; validation-before-persist; write-only calendar credentials; template override migration + allowlist substitution + fallback warning; historical-row preservation tests |
| **T3** | **SC-3:** Host browses bookings with statuses and calendar-sync warnings, and can cancel a booking from the dashboard | Booking list view joining booking + calendar-pointer + outbox state; sync-warning surfacing (from Phase 5 warning state); cancel POST via existing service/saga with CSRF; confirmation form for destructive action (D-62) |
| **T4** | **SC-4:** Availability troubleshooter explains "why is this slot/day unavailable" using the engine's reason codes | Troubleshooter view reusing real engine inputs (`DayOutcome`/`RuleReason`); fixed machine-friendly reason codes + host-readable explanations for all six states; no provider-error-as-rule-exclusion; reason-code coverage tests |

**Dependency order:** T1 (auth foundation) → T2, T3, T4 (all depend on T1; mutually independent thereafter).

---

*Research complete. Ready for planning (06-01-PLAN). No implementation, commit, or push performed.*
