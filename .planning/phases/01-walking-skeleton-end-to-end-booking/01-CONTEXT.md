# Phase 1: Walking Skeleton — End-to-End Booking - Context

**Gathered:** 2026-11-20
**Status:** Ready for planning

> **NOTE — defaults locked:** All decisions below were Claude-recommended defaults
> applied after the discussion clarify forms timed out unanswered (2026-11-20).
> **Locked by user 2026-11-20** (plan-phase gate: "Lock defaults as-is").
> They MAY still be overridden by the user at any time before or during planning.

<domain>
## Phase Boundary

A single binary that boots on any Linux box from TOML/env config, self-migrates a
SQLite (WAL) database containing the FULL v1 schema (including the double-booking
partial unique index and outbox/token tables), and serves a minimal public slot
page at `/h/{host-slug}/{event-slug}` where a visitor books a real, persisted
booking end-to-end — **calendar-blind** (no CalDAV yet). The time model
(local wall-clock + IANA zone, DST-safe slot grid) is locked in this phase.
Event types and global availability are seeded via config (dashboard CRUD is
Phase 6). Public routes are rate-limited.

Out of this phase (fixed boundary): CalDAV read (Phase 2), reschedule/cancel
tokens (Phase 3), email/outbox drain (Phase 4), write-back (Phase 5), dashboard
and admin auth (Phase 6), packaging proof/musl/cross-build (Phase 7).

</domain>

<decisions>
## Implementation Decisions

### Config & CLI shape
- **D-01:** TOML layout: `[server]` (bind addr, base_url, db_path), `[admin]` (argon2 password_hash), `[host]` (slug, display name, timezone), `[[event_types]]` (slug, title, duration, video config; rule fields buffer/min-notice/window/custom-hours parsed but only enforced from Phase 2), `[availability]` weekly hours + date overrides, `[smtp]` and `[[caldav]]` keys accepted (schema-ready, unused until their phases). Config + env loading via the `config` crate.
- **D-02:** Env overrides use `BOOKIE__SECTION__KEY` (double-underscore, config-crate default). CLI surface: `bookie serve --config <path>` with default search `./config.toml` then `/etc/bookie/config.toml`; `bookie hash-password` helper to produce the admin argon2 hash; `bookie --version`.

### Booking page UX
- **D-03:** Slot page = day strip (next 14 days, days with zero slots disabled) + slot grid grouped morning/afternoon/evening; server-rendered (askama) with htmx day-switching — no SPA, no JS build step.
- **D-04:** Visitor timezone auto-detected via inline `Intl` JS; visible "Showing times in {zone} — change" selector; the override persists in a cookie.
- **D-05:** After booking: dedicated confirmation page with full details plus an .ics download link generated on the fly (icalendar crate). Email confirmation arrives in Phase 4 — the page notes it.
- **D-06:** Visual style: minimal and clean, system font stack, light/dark via `prefers-color-scheme`, single configurable accent color (CloudMeet's brand-color equivalent). Hand-written utility CSS embedded in the binary — no Tailwind build step.

### Time policy
- **D-07:** DST policy: a slot whose local start falls in a spring-forward gap is EXCLUDED; fall-back ambiguous times keep the FIRST (earlier-offset) occurrence. Policy documented in code and locked by tests covering EU and US transitions plus a half-hour-offset zone (Asia/Kolkata).
- **D-08:** All visitor-facing times display in the visitor's timezone; calendar-day boundaries for the day strip are evaluated in the visitor's timezone. Storage remains local wall-clock + IANA zone (host), UTC derived — never the reverse.

### Video links
- **D-09:** Per event type `video = "jitsi" | "custom" | "none"` (Google Meet / Microsoft Teams are realized as `custom` templates — no API-created meetings). `jitsi` preset generates `https://{jitsi_host}/bookie-{slug}-{n}` with configurable `jitsi_host` (default `meet.jit.si`). `custom` is a URL template supporting `{code}` (random alphanumeric) and `{slug}` placeholders. The link is generated at booking confirmation and stored on the booking row.

### Claude's Discretion
- Rate limiter parameters (per-IP token bucket, 429 + Retry-After) and where it sits in the tower stack.
- Crate/module layout inside the workspace (lib + bin split, module names) — follow research ARCHITECTURE.md folder sketch where sensible.
- CSS micro-architecture, test harness layout, sqlx migration file numbering style.

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Project planning
- `.planning/PROJECT.md` — core value, constraints, Key Decisions table (stack, bridge-only Google, vertical MVP)
- `.planning/REQUIREMENTS.md` — the 8 REQ-IDs this phase delivers (AVAIL-01, AVAIL-03, BOOK-01, BOOK-02, SEC-03, TIME-01, TIME-02, TIME-03) + Notes on arbiter/fail-closed
- `.planning/ROADMAP.md` §"Phase 1" — goal, success criteria (5), Mode: mvp

### Research (phase-relevant sections)
- `.planning/research/ARCHITECTURE.md` — pure availability engine seam, partial unique index claim pattern, data model sketch (bookings local_start + zone_id, outbox/token tables), folder structure, build order
- `.planning/research/PITFALLS.md` — Pitfalls 1–3 (UTC-instant storage, DST gap/ambiguous policy) and the rate-limiting/security items mapped to this phase
- `.planning/research/STACK.md` — exact crate versions (axum 0.8.9, sqlx 0.9.1 bundled SQLite, icalendar 0.17, askama 0.16, htmx 4 vendored, config 0.15, argon2 0.6) and the sqlx 0.9 breaking-surface note
- `.planning/research/SUMMARY.md` — executive summary + phase implications

### External reference
- https://github.com/dennisklappe/CloudMeet — feature reference only (booking page flow, per-event rules vocabulary); its Cloudflare architecture is the anti-pattern

No external specs/ADRs exist beyond the above.

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- Greenfield repo — no code yet. Owner's proven patterns live in sibling projects (MoriNet, SaussuNet: axum + sqlx + SQLite WAL + embedded migrations + TOML config + systemd deploy), but note **sqlx 0.9 breaking surface** vs their 0.8 usage (SqlSafeStr, sqlx.toml, Migrate trait changes) — plan the port explicitly.

### Established Patterns
- Research-mandated seams: pure availability engine (no I/O, injected clock), full schema (incl. partial unique index + outbox/token tables) created in Phase 1 migrations even though consumers land in Phases 3–5, `CalendarProvider` trait stub so Phase 2 plugs in without reshaping.

### Integration Points
- Binary boot: config load → DB open (WAL) → embedded migrations → scheduler stub (no-op in Phase 1) → axum router (public routes only) → serve.
- Walking-skeleton acceptance slice: boot → config → migrate → real booking write → read-back via slot page.

</code_context>

<specifics>
## Specific Ideas

- Day-strip + grouped slot grid mirrors the CloudMeet booking page vocabulary the user pointed at, but server-rendered.
- "Copy one file, run anywhere" is the marketing claim — Phase 1 boots clean on a plain Linux box with zero runtime deps (bundled SQLite, rustls only).

</specifics>

<deferred>
## Deferred Ideas

None — discussion stayed within phase scope. (Config keys for SMTP/CalDAV are
accepted-but-inert in Phase 1 by design, not scope creep.)

</deferred>

---

*Phase: 1-Walking Skeleton — End-to-End Booking*
*Context gathered: 2026-11-20 (defaults applied after clarify timeouts; locked by user 2026-11-20 at plan-phase gate)*
