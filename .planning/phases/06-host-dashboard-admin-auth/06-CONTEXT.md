# Phase 6: Host Dashboard & Admin Auth - Context

**Gathered:** 2026-12-18
**Status:** Ready for planning
**Source:** ROADMAP.md + REQUIREMENTS.md + repository inspection; autonomous yolo defaults applied

<domain>
## Phase Boundary

Deliver the single-host administration surface: password login and revocation-safe sessions, authenticated CRUD over existing scheduling resources, booking visibility/cancellation with calendar-sync diagnostics, and an availability explanation view. This phase replaces config-only administration for those resources; it does not add SSO, multi-user accounts, recurring meetings, proprietary calendar APIs, payments, or a new public booking flow.

</domain>

<decisions>
## Implementation Decisions

### Authentication and sessions
- **D-51:** Single-host password authentication uses only `[admin].password_hash` (Argon2id PHC) from config. No plaintext password, account registration, password-reset email, OIDC, MFA, or user table. The existing `bookie hash-password` command remains the provisioning path.
- **D-52:** Use opaque random server-side session tokens in an `HttpOnly; Secure; SameSite=Strict; Path=/` cookie. Store only SHA-256 token hashes in SQLite. Secure is always set; deployments behind HTTP loopback may use a separate, explicitly documented test-only seam, never a production insecure-cookie fallback. Sessions expire after 8 hours and are invalidated server-side on logout. No session fixation or permanent browser cookie.
- **D-53:** Protect the complete dashboard route group, including fragments and mutations. Unauthenticated dashboard requests return 401 for API/fragment requests and redirect to login for full pages. Login attempts use a dedicated per-IP fixed-window limiter separate from the public booking limiter; generic login failures and 429 responses do not reveal whether an account exists. Successful login resets that login-attempt bucket. Do not log passwords, session tokens, or cookie values.
- **D-54:** All dashboard mutations require the same authenticated host session plus CSRF protection. Use a per-session random CSRF token stored only as a hash and required on every POST form/mutation; reject missing or mismatched tokens. Public tokenized visitor actions remain on their existing routes and are not replaced by dashboard auth.

### Dashboard data and mutations
- **D-55:** Reuse the existing SQLite tables and domain rules for event types, global/per-event weekly rules, date overrides, calendar connections and email templates. Add only the schema required for server-side sessions, CSRF state, and persisted email-template customizations. Do not create a parallel scheduling model.
- **D-56:** Dashboard CRUD is authenticated host administration over the same rows consumed by booking, availability, calendar write-back, and email rendering. Updates must be validated before persistence and preserve existing fail-closed behavior. Disabling/deactivating resources must not delete historical bookings or break already queued email rendering.
- **D-57:** Calendar credentials are write-only in the dashboard. The UI may create, test, edit, and delete connections, but list/detail responses never return CalDAV passwords. Editing a connection without supplying a new password retains the existing credential; supplying a new password replaces it. Deleting a connection must not silently rewrite historical booking calendar pointers. CalDAV URL validation and SSRF restrictions remain enforced at the domain/config boundary.
- **D-58:** Email templates support the existing five outbound kinds, with safe default embedded Askama templates and optional per-kind HTML overrides stored in SQLite. Only an explicit allowlisted placeholder vocabulary is substituted; unknown placeholders and malformed templates are rejected before save. Rendering retains the current PII whitelist and never exposes visitor notes or additional attendee emails. Invalid custom templates fall back to the embedded default with a visible warning rather than breaking sends.
- **D-59:** Booking administration lists bookings with status and calendar synchronization diagnostics derived from persisted provider/write-back state. Cancellation from the dashboard uses the existing booking cancellation/service and outbox/saga path, not a direct status UPDATE. It is a POST mutation with CSRF protection; historical rows remain inspectable.
- **D-60:** Availability troubleshooting reuses the real engine inputs and returns fixed, machine-friendly reason codes plus host-readable explanations for blocked day, outside hours, booking window, minimum notice, fully booked, and calendar unreachable. It must not infer availability from template copy or present a provider error as a rule exclusion.

### UI and operability
- **D-61:** Extend the existing Askama/HTMX/server-rendered design with embedded CSS only. No JavaScript framework, CDN, external font, component registry, or runtime template engine. Reuse `/static/css/app.css` and the existing accent token. Dashboard navigation uses semantic forms, tables, and clear empty/error states; no new third-party assets.
- **D-62:** Keep dashboard copy concise and English. Primary actions are Save, Add, and Cancel booking. Destructive actions require an explicit confirmation form. Empty states explain the next action; errors state the problem and corrective path without exposing SQL, credentials, stack traces, or internal URLs.

### Verification and security
- **D-63:** Add behavior-first TDD for each new behavior: write the acceptance test, observe RED for the missing behavior, implement minimally, then observe GREEN. Race-sensitive admin mutations use deterministic database transactions/interleavings rather than sleeps. Existing public booking, CalDAV, outbox, and calendar-saga suites must remain unchanged and green.
- **D-64:** Threat model at ASVS L1 minimum, blocking high-severity findings. Cover authentication bypass, session theft/fixation, CSRF, login brute force, credential disclosure, SSRF, unsafe template substitution, PII exposure, IDOR/cross-resource mutation, and cancellation bypass. Automated router tests must prove unauthenticated and cross-session access fails closed.
- **D-65:** Verification must execute real HTTP flows against the production router and inspect SQLite state. Where browser automation is unavailable, HTTP form/cookie flows plus rendered-HTML assertions are sufficient; do not claim visual/browser UAT without running it. Finish with fmt, clippy all targets warnings denied, full tests, code review, and phase verification.

### Claude's Discretion
- Exact route names, form field shapes, database column names, session cleanup cadence, validation messages, and table layout are delegated to planning/execution while preserving D-51 through D-65 and existing project conventions.
- No pending user confirmation gates remain: all choices above are reversible yolo defaults and may be overridden later without changing the phase's ROADMAP requirements.

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Product and scope
- `.planning/ROADMAP.md` — Phase 6 goal, AUTH-01, AUTH-02, DASH-01, DASH-02, DASH-03 and four success criteria.
- `.planning/REQUIREMENTS.md` — AUTH, DASH, SEC and v2 deferrals; traceability for this phase.
- `.planning/PROJECT.md` — locked stack, single-host/CalDAV/SMTP constraints, Key Decisions.

### Existing architecture and patterns
- `.planning/phases/01-walking-skeleton-end-to-end-booking/01-PATTERNS.md` — Axum/AppState, SQLx 0.9 runtime queries, migrations, Askama, injection seams, and port notes.
- `.planning/phases/02-real-availability-caldav-busy-read-rules-engine/02-CONTEXT.md` — fail-closed availability, SSRF, secret and provider health decisions.
- `.planning/phases/04-email-durable-outbox/04-CONTEXT.md` — durable email/outbox behavior and template constraints.
- `.planning/phases/05-calendar-write-back-saga/05-CONTEXT.md` — calendar write-back/cancellation and sync-state constraints.
- `src/config.rs`, `src/db/mod.rs`, `src/db/models.rs`, `migrations/`, `src/http/mod.rs`, `src/http/middleware.rs`, `src/http/public.rs`, `src/booking/service.rs`, `src/booking/tokens.rs`, `src/email/render.rs`, `src/availability/engine.rs`, `src/availability/rules.rs` — implementation surfaces and existing conventions.
- `templates/base.html`, `templates/*.html`, `static/css/app.css`, `tests/common/mod.rs`, `tests/ui_contract.rs` — UI, assets, and test harness contracts.

No external product specification applies. The roadmap requirements and decisions above are the complete phase contract.

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `argon2 = 0.6`, `rand = 0.10`, `sha2`, `hex`: password verification, random session/CSRF tokens and hashed storage without another crypto stack.
- `Store`, runtime `sqlx::query_as` with bound parameters, embedded migrations and WAL: persistence for sessions and dashboard-owned resources.
- `AppState`, Axum router/layer patterns, injected clock and provider/writer/mail traits: production router and deterministic tests.
- Existing Askama base template, embedded CSS and HTMX: dashboard pages without new frontend dependencies.
- Existing availability engine `DayOutcome`/`RuleReason`: troubleshooter source of truth.
- Existing booking service, token self-service and outbox/calendar saga: dashboard cancellation must reuse these paths.

### Established Patterns
- Library modules do not import Axum; only `http/` and the binary do.
- Secrets use opaque columns/SecretString and are never logged or rendered.
- Config seeding is idempotent, but Phase 6 dashboard writes become the administration surface while preserving historical rows.
- Tests use `tower::ServiceExt::oneshot`, `tests/common` config/store/router helpers and deterministic clocks.

### Integration Points
- New admin auth/session/CSRF state joins `AppState` and a separate protected dashboard router group.
- New migrations extend existing SQLite schema; dashboard models use the current tables where possible.
- Booking list/cancel joins existing booking, calendar and outbox state.
- Troubleshooter joins the same availability rules/overrides/busy reads used by public slots.

</code_context>

<specifics>
## Specific Ideas

No external visual reference was supplied. The dashboard must match Bookie's existing lightweight server-rendered visual language rather than introducing a new design system.

</specifics>

<deferred>
## Deferred Ideas

- OIDC SSO, MFA, multiple users/tenants, password reset email and role-based access remain deferred per PROJECT/REQUIREMENTS.
- Recurring meetings, native Google/Microsoft APIs, payments, hosted SaaS, and a new public booking experience remain out of scope.

</deferred>

---

*Phase: 6-Host Dashboard & Admin Auth*
*Context gathered: 2026-12-18 via autonomous yolo defaults*
