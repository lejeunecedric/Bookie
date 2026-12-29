# Roadmap: Bookie

## Overview

Bookie is built as a sequence of vertical MVP slices, each one an end-to-end deepening of the core promise: *a visitor books a real slot that respects the host's actual calendar, and the event lands on that calendar — deployed by copying one binary anywhere.* Phase 1 is a walking skeleton (binary boots → TOML/env config → SQLite WAL with embedded migrations → a real booking persisted end-to-end → minimal public slot page, calendar-blind). Phase 2 makes availability real (CalDAV busy read, fail-closed, full rules engine). Phases 3–5 harden the booking promise (race-proof claims + tokenized self-service, durable email outbox + reminders, CalDAV write-back saga). Phase 6 adds the host dashboard and admin auth over the working subsystems. Phase 7 proves the deploy story (musl static binaries, FROM scratch container, /healthz, systemd/backup docs) as an acceptance gate, not an afterthought.

The build order follows the research's dependency rationale: the time model is locked before slot logic; the pure availability engine sits behind a `CalendarProvider` trait so the CalDAV client builds against a fake; the partial unique index and outbox tables are created in the Phase 1 schema even though the saga lands in Phases 4–5; write-back lands after the outbox because the compensation path *is* the outbox.

## Prochaine release — préparation

**Requirements:** REQ-HL-01, REQ-HL-02, REQ-HL-03, REQ-HL-04

- Sélecteur de langue vertical dans la barre publique, à l'opposé du logo : voir [le plan quick](quick/header-language-selector/PLAN.md).
- Statut : implémentation en revue sur un worktree isolé ; aucune release ni mise en production créée pour ce lot.

## Phases

**Phase Numbering:**
- Integer phases (1, 2, 3): Planned milestone work
- Decimal phases (2.1, 2.2): Urgent insertions (marked with INSERTED)

Decimal phases appear between their surrounding integers in numeric order.

- [x] **Phase 1: Walking Skeleton — End-to-End Booking** - Binary boots, config, full schema, time model, a real booking persisted from a minimal public slot page (calendar-blind) (completed 2026-11-22)
- [x] **Phase 2: Real Availability — CalDAV Busy Read + Rules Engine** - Visitor sees open slots from the host's actual calendar and full availability rules, fail-closed (completed 2026-12-16)
- [x] **Phase 999.1: kMeet video preset — zero-API room URLs** - Infomaniak hosts get first-class zero-API kMeet room links at booking time (promoted from backlog 2026-12-16) (completed 2026-12-16)
- [x] **Phase 3: Race-Proof Booking + Tokenized Self-Service** - Double-booking impossible under concurrency; visitor reschedules/cancels via secure token links (completed 2026-12-17)
- [x] **Phase 4: Email & Durable Outbox** - Confirmation/.ics, cancellation/reschedule notices, idempotent reminders — all side effects via outbox + scheduler loop (completed 2026-12-17)
- [x] **Phase 5: Calendar Write-Back Saga** - Confirmed bookings appear on the host's CalDAV calendar with ETag discipline and compensation (completed 2026-12-18)
- [x] **Phase 6: Host Dashboard & Admin Auth** - Single-admin login and CRUD over event types, availability, calendars, templates; booking list; troubleshooter (completed 2026-12-18)
- [x] **Phase 7: Packaging & Deploy Proof** - musl static binaries (x86_64 + aarch64), FROM scratch container, /healthz, systemd + deploy/backup docs (completed 2026-12-19; musl build + docker build NOT verified — no musl-gcc/docker in environment)

## Phase Details

### Phase 1: Walking Skeleton — End-to-End Booking
**Goal:** A visitor opens a public slot page and books a real slot that is persisted end-to-end (calendar-blind), on a binary that boots anywhere with TOML/env config and a self-migrating SQLite WAL database.
**Mode:** mvp
**Depends on:** Nothing (first phase)
**Requirements:** AVAIL-01, AVAIL-03, BOOK-01, BOOK-02, SEC-03, TIME-01, TIME-02, TIME-03
UI hint: yes
**Success Criteria** (what must be TRUE):
  1. Copying the binary to a clean Linux machine and running it with TOML/env config boots the server and self-migrates the SQLite (WAL) database — the full v1 schema, including the double-booking partial unique index and outbox/token tables, exists from day one.
  2. Visitor opens `/h/{host-slug}/{event-slug}` and sees open slots computed in the host timezone and displayed in the visitor's auto-detected timezone, with a visible manual timezone override.
  3. Visitor submits name, email, notes, and optional extra attendees and the booking is persisted; event types (slug, title, duration, video link) and global weekly hours/timezone are seeded via config until dashboard CRUD lands in Phase 6.
  4. Bookings are stored as local wall-clock + IANA zone_id (UTC derived, never the reverse); DST gap/ambiguous local times are excluded from slot generation, locked by tests covering EU/US transitions and Asia/Kolkata.
  5. Public booking routes are rate-limited (burst traffic is rejected with 429 before touching the booking path).
**Plans**:
- [x] 01-01-PLAN.md — Walking skeleton: boot → config → full-schema self-migration → real booking → read-back (wave 1)
- [x] 01-02-PLAN.md — DST-safe time model + pure availability engine, surfaced in the visitor's timezone (wave 2)
- [x] 01-03-PLAN.md — UI-SPEC contract: day strip + htmx, tz selector, confirmation + .ics, video links (wave 3)
- [x] 01-04-PLAN.md — Per-IP rate limiting (SEC-03) + phase acceptance hardening (wave 4)

### Phase 2: Real Availability — CalDAV Busy Read + Rules Engine
**Goal:** The slot page becomes honest: open slots are the intersection of weekly hours, overrides, per-event rules, and the host's actual CalDAV busy time — and an unreachable calendar yields no slots, never stale-open ones.
**Mode:** mvp
**Depends on**: Phase 1
**Requirements:** AVAIL-02, AVAIL-04, BOOK-06, CAL-01, CAL-02, CAL-03, CAL-07, SEC-02, SEC-04
UI hint: yes
**Success Criteria** (what must be TRUE):
  1. Host connects a CalDAV account (base URL + username + password/token) and a test button reports step-level results (discovery → principal → calendar-home → calendar); Google is documented as bridge-only (vdirsyncer/DavX5), stated up front in the README, no XOAUTH2.
  2. Visitor slots exclude busy time read via `calendar-query` REPORT with client-side RRULE expansion (DTSTART-anchored, honoring EXDATE/RECURRENCE-ID/TRANSP); `free-busy-query` is only an opportunistic fast-path.
  3. Busy data is cached with TTL and staleness refresh; when the calendar is unreachable the page offers zero bookable slots and distinguishes calendar-unreachable vs fully-booked vs rules-exclude.
  4. Slots respect per-event rules (buffer before/after, minimum notice, booking window, custom weekly hours), global weekly availability/timezone, and date overrides (blocked days / special hours).
  5. Admin-supplied CalDAV URLs are SSRF-guarded (private ranges blocked by default, explicit opt-in flag for LAN calendars); CalDAV/SMTP secrets live in opaque byte columns, file perms 0600, never logged.
**Plans**:
- [x] 02-01-PLAN.md — Secure Connection Foundations — SSRF Guard, Secrets at Rest, Config Seeding, Migration 0005 (wave 1)
- [x] 02-02-PLAN.md — Connection Truth — Dependency Groundwork, Request-Time SSRF Pinning, Discovery Chain, `bookie caldav-test` (wave 2)
- [x] 02-03-PLAN.md — Honest Slots End-to-End — Provider Trait Evolution, calendar-query REPORT + RRULE Expansion, Busy Cache, Fail-Closed Wiring (wave 3)
- [x] 02-04-PLAN.md — Expansion Hardening + Provider Resilience — RRULE Fixture Matrix, DST Cross-Check, Single-Flight/Backoff, Free-Busy Fast-Path (wave 4)
- [x] 02-05-PLAN.md — Honest Reasons — Per-Event Rules Enforcement + the Three BOOK-06 No-Slot States (wave 5)
- [x] 02-06-PLAN.md — Provider Docs — Google Bridge-Only README, Interop Matrix, Manual Test Checklist (wave 5)

### Phase 3: Race-Proof Booking + Tokenized Self-Service
**Goal:** Two visitors can never hold the same slot under any concurrency, and visitors can reschedule or cancel their own booking through secure, single-use tokenized links from the confirmation email.
**Mode:** mvp
**Depends on**: Phase 2
**Requirements:** BOOK-03, BOOK-04, BOOK-05, SEC-01
UI hint: yes
**Success Criteria** (what must be TRUE):
  1. A 20-way parallel booking test against a single slot yields exactly one winner — the DB partial unique index inside the `BEGIN IMMEDIATE` claim transaction is the arbiter, not application-level checks.
  2. Visitor clicks the reschedule link from the confirmation email, picks a new slot, and the booking moves; the slot is re-validated through the same claim path.
  3. Visitor cancels via the tokenized link; the booking is marked cancelled and the slot becomes bookable again (host-side dashboard cancellation arrives with Phase 6).
  4. Reschedule/cancel tokens are ≥128-bit, scoped, expiring, and single-use — expired, reused, or cross-scoped tokens are rejected with a clear page state.
**Plans**:
- [x] 03-01-PLAN.md — Race Proof — 20-Way Concurrent Booking, Exactly One Winner (wave 1)
- [x] 03-02-PLAN.md — Ownership Proof — Per-Booking Confirmation Secret Gates the Booking Pages (wave 2)
- [x] 03-03-PLAN.md — Tokenized Self-Service — Reschedule + Cancel on the Confirmation Page (wave 3)

### Phase 4: Email & Durable Outbox
**Goal:** Every outbound side effect (confirmation with .ics, cancellation/reschedule notices, reminders) flows through a durable SQLite outbox drained by a scheduler loop — never inline in a request — and survives restarts without double-sending.
**Mode:** mvp
**Depends on**: Phase 3
**Requirements:** DEPLOY-05, MAIL-01, MAIL-02, MAIL-03, MAIL-04, MAIL-05, BOOK-04
**Superseded contracts (planner note):** Phase 3 success criterion 2 (reschedule MOVE flow, BOOK-04) was documented as a known high-severity gap in 03-03-SUMMARY.md but never executed — the confirmation page's reschedule link 404s. Plan 04-02 absorbs it (PD-43): emailed links must resolve (D-20), so the move flow ships here. REQUIREMENTS.md re-traced BOOK-04 → Phase 4.
**Success Criteria** (what must be TRUE):
  1. Visitor receives a confirmation email with a .ics attachment via SMTP configured in TOML/env (:587 authenticated submission, rustls).
  2. Cancellation and reschedule notifications reach the affected parties; each email type can be enabled/disabled and its template customized.
  3. Reminder emails fire at 24 h and 1 h before the meeting, idempotently — a process restart mid-flight produces no double-send.
  4. All outbound side effects are outbox rows with status/attempts/next_retry_at, drained by an in-process scheduler tick and optionally by `POST /api/cron/run` gated by a required CRON_SECRET; no SMTP call ever runs inside a request.
**Plans**:
- [x] 04-01-PLAN.md — Durable Outbox Foundation: Migration 0008 + Outbox Store Layer (wave 1)
- [x] 04-02-PLAN.md — Reschedule Move Flow: BOOK-04 Catch-Up (wave 1)
- [x] 04-03-PLAN.md — Email Config Sections + SMTP Transport (lettre + Test Seam) (wave 2)
- [x] 04-04-PLAN.md — Booking Outbox Seeding: Confirmation + Reminders in the Claim Transaction (wave 3)
- [x] 04-05-PLAN.md — Email Rendering: askama Templates, Text Alternative, .ics Reuse, Override Dir (wave 3)
- [x] 04-06-PLAN.md — Drain Loop + Startup Tick + POST /api/cron/run (CRON_SECRET) (wave 4)
- [x] 04-07-PLAN.md — Cancellation + Reschedule Notices, Host Copies, Phase E2E Close-Out (wave 5)

### Phase 5: Calendar Write-Back Saga
**Goal:** The booking promise completes: a confirmed booking writes a VEVENT into the host's chosen CalDAV calendar, reschedule/cancel update it in place with verbatim ETag discipline, and a failed write never unbooks the visitor.
**Mode:** mvp
**Depends on**: Phase 4
**Requirements:** CAL-04, CAL-05, CAL-06
**Success Criteria** (what must be TRUE):
  1. A confirmed booking creates a VEVENT in the host's chosen calendar with TZID-qualified times, organizer, attendees, video link, and description.
  2. Reschedule and cancel update or delete the CalDAV event using the stored href/etag with verbatim ETag handling (`If-None-Match: *` on create, `If-Match` on update, 412 → re-read-retry).
  3. A failed calendar write keeps the booking confirmed, retries via the durable outbox with backoff, and records a visible warning state (surfaced in the dashboard in Phase 6).
  4. A reconciliation job finds orphan calendar events by the `bookie-` UID prefix.
**Plans**:
- [x] 05-01-PLAN.md — Write-Back Schema Foundation: Migration 0009 + Pointer Accessors (wave 1)
- [x] 05-02-PLAN.md — CalendarWriter Seam: Conditional PUT/DELETE with Verbatim ETag Discipline (wave 1)
- [x] 05-03-PLAN.md — [calendar] write_to Config + Boot Write-Back Selection (D-28) (wave 2)
- [x] 05-04-PLAN.md — Write-Back VEVENT Builder: UID, Organizer, Attendees, RFC 5545 Escaping (wave 2)
- [x] 05-05-PLAN.md — Drain Kind-Dispatch + Calendar Saga Execution (D-29/D-31/D-33) (wave 3)
- [x] 05-06-PLAN.md — Booking-Transaction Seeding: calendar_create / update / delete (wave 3)
- [x] 05-07-PLAN.md — Reconciliation: Orphan/Ghost Detection on the 60 s Tick (wave 4)
- [x] 05-08-PLAN.md — Phase E2E Close-Out: The Saga Proven at the Wire Level (wave 5)

### Phase 6: Host Dashboard & Admin Auth
**Goal:** The host runs everything from a password-protected dashboard: CRUD over event types, availability, calendars, and email templates; booking management with sync warnings; and a troubleshooter that explains any unavailable slot.
**Mode:** mvp
**Depends on**: Phase 5
**Requirements:** AUTH-01, AUTH-02, DASH-01, DASH-02, DASH-03
UI hint: yes
**Success Criteria** (what must be TRUE):
  1. Host logs in with the admin password from config (argon2 hash); sessions use hardened cookie flags, login is rate-limited, and logout invalidates the session.
  2. Host CRUDs event types, availability rules + date overrides, calendar connections, and email templates from the dashboard (replacing config seeding).
  3. Host browses bookings with statuses and calendar-sync warnings, and can cancel a booking from the dashboard.
  4. The availability troubleshooter explains "why is this slot/day unavailable" using the engine's reason codes.
**Plans**:
- [x] 06-01-PLAN.md — Admin authentication, sessions, CSRF and logout (wave 1)
- [x] 06-02-PLAN.md — Authenticated dashboard CRUD (wave 2)
- [x] 06-03-PLAN.md — Booking list, sync warnings and cancellation (wave 2)
- [x] 06-04-PLAN.md — Availability troubleshooter (wave 2)

### Phase 7: Packaging & Deploy Proof
**Goal:** The "copy one file, run anywhere" claim is proven as an acceptance gate: static musl binaries, a FROM scratch container, honest health reporting, and deploy/backup documentation.
**Mode:** mvp
**Depends on**: Phase 6
**Requirements:** DEPLOY-01, DEPLOY-02, DEPLOY-03, DEPLOY-04
**Success Criteria** (what must be TRUE):
  1. Single static musl binaries (x86_64 + aarch64) with embedded SQLite boot on a clean minimal host and self-migrate at startup with no runtime dependencies.
  2. A `FROM scratch` container image with bundled tzdata runs and serves bookings end-to-end.
  3. `/healthz` distinguishes process-up from calendar-reachable and DB-writable.
  4. TOML + env config, a systemd unit, and deploy/backup docs ship with the release — including the "DB on local disk — WAL breaks on NFS" warning.
**Plans**:
- [x] 07-01-PLAN.md — Packaging & Deploy Proof: /healthz, webpki-roots TLS, build script, Dockerfile, systemd, deploy docs (wave 1)

## Progress

**Execution Order:**
Phases execute in numeric order: 1 → 2 → 3 → 4 → 5 → 6 → 7

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 1. Walking Skeleton — End-to-End Booking | 4/4 | Complete    | 2026-11-22 |
| 2. Real Availability — CalDAV Busy Read + Rules Engine | 6/6 | Complete    | 2026-12-16 |
| 3. Race-Proof Booking + Tokenized Self-Service | 3/3 | Complete   | 2026-12-17 |
| 4. Email & Durable Outbox | 7/7 | Complete    | 2026-12-17 |
| 5. Calendar Write-Back Saga | 8/8 | Complete    | 2026-12-18 |
| 6. Host Dashboard & Admin Auth | 4/4 | Complete    | 2026-12-18 |
| 7. Packaging & Deploy Proof | 1/1 | Complete*   | 2026-12-19 |

\* Phase 7 complete with documented caveats: musl cross-build and docker build were NOT verified (no musl-gcc/docker in environment). /healthz, webpki-roots TLS wiring, systemd unit, and deploy docs are fully verified.

## Backlog

### Phase 999.1: kMeet video preset — zero-API room URLs (BACKLOG)

**Goal:** Add a `kmeet` video preset to the D-09 video system so Infomaniak hosts get first-class kMeet links: generate `https://{kmeet_host}/{prefix}-{slug}-{code}` at booking time with a configurable host (default `kmeet.infomaniak.com`), no API calls — kMeet rooms materialize lazily on join, per Infomaniak's developer docs. Currently expressible via `custom` templates; the preset makes it discoverable and validated. Rationale and evidence: `.planning/research/BOOKING-FLOW-REFERENCE.md` §3b.
**Requirements:** AVAIL-05
**Depends on:** Phase 1 (D-09 video system, shipped)
**Promoted:** 2026-12-16 — entered the active sequence after the Phase 2 closeout (user decision); mainline Phases 3–7 remain queued
**Success Criteria** (what must be TRUE):
  1. An event type configured with `video = "kmeet"` produces, at booking confirmation, a room URL `https://{kmeet_host}/bookie-{slug}-{code}` (8-char alphanumeric code, unique per booking) stored on the booking row — with zero outbound API calls.
  2. `kmeet_host` is a global config value (default `kmeet.infomaniak.com`, env-overridable per the existing BOOKIE__* discipline); config validation accepts the `kmeet` mode and still rejects unknown modes with an explicit error.
  3. The preset is discoverable: config.example.toml and at least one doc surface (README or docs/) present kMeet as a first-class preset with the zero-API rationale.
**Plans**:
- [x] 999.1-01-PLAN.md — kmeet Config Surface — Video Section, Vocabulary Validation, Example Config (wave 1)
- [x] 999.1-02-PLAN.md — kmeet Generation + Wiring + Docs — Room URLs at Booking Time (wave 2, depends on 999.1-01)
