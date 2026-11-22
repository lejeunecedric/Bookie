# Bookie

## What This Is

Bookie is an open-source Calendly alternative: a self-hosted meeting scheduler where visitors pick an open slot from a public booking page and the booking lands on the host's calendar with confirmation emails and reminders. It is built around **CalDAV** (Google, iCloud, Fastmail, Nextcloud, Radicale — anything that speaks the protocol) and ships as a **single static binary with SQLite**, so it runs on any VPS, Raspberry Pi, or container without external services.

CloudMeet (github.com/dennisklappe/CloudMeet) is the feature reference: event types with per-event rules, availability windows, buffers, email customization. Bookie deliberately does not inherit its Cloudflare-only architecture (Workers, D1, KV) or its Google/Outlook proprietary API integrations.

## Core Value

A visitor can book a real slot that respects the host's actual calendar (via CalDAV) and availability rules, and the event appears on the host's calendar — deployed by copying one binary to any machine.

## Requirements

### Validated

<!-- Shipped and confirmed valuable. -->

- [x] Global weekly availability + timezone — Phase 1 (config-seeded, DST-safe engine, 2026-11-22)
- [x] Booking form: name, email, attendees, notes, video link choice — Phase 1 (2026-11-22)
- [x] Configurable video links (Jitsi / Google Meet / Microsoft Teams / custom URL) — no API-created meetings — Phase 1 as jitsi/custom/none presets per D-09 (Meet/Teams realized as custom templates) (2026-11-22)

### Active

<!-- Current scope. Building toward these. -->

- [ ] Public booking page showing real availability from the host's CalDAV calendars
- [ ] Booked events written into the host's CalDAV calendar (with video link + attendee info)
- [ ] Busy/free reading from CalDAV so existing events block slots
- [ ] Multiple event types (e.g. 30 min, 1 h) with per-event rules: buffer, minimum notice, booking window, custom weekly hours *(event types + duration/slug/video ship via config since Phase 1; per-event rule enforcement lands Phase 2)*
- [ ] Confirmation / cancellation / reschedule / reminder emails over plain SMTP
- [ ] Host dashboard to manage event types, availability, calendars, emails, profile
- [ ] Single admin login (password from config); OIDC SSO deferred
- [ ] Single static binary + SQLite; no external services required
- [ ] Runs anywhere: bare binary (systemd), and trivially inside a container

### Out of Scope

<!-- Explicit boundaries. Includes reasoning to prevent re-adding. -->

- Recurring meetings (RRULE series) — CloudMeet deliberately omits them; every booking is a single meeting, attendees re-book. Revisit after v1 validation.
- Native Google Calendar / Microsoft Graph API integrations — CalDAV covers Google/iCloud/Fastmail/Nextcloud/Radicale with one code path; proprietary APIs add OAuth app registration friction per provider.
- Multi-user / multi-tenant — one host per instance keeps auth, data model, and CalDAV credential handling simple.
- Cloudflare Workers / serverless deployment target — the whole point is escaping platform lock-in.
- Hosted SaaS offering — Bookie is self-hosted software.
- Payment collection / paid bookings — Calendly charges for this; not v1.

## Context

- Reference project: CloudMeet (MIT, SvelteKit + Cloudflare Pages/Workers + D1 + KV, 560+ stars). Its feature set (per-event-type rules, email settings, availability model) is the benchmark; its architecture is the anti-pattern we are escaping.
- CloudMeet's own FAQ confirms recurring meetings and its architecture constraints (one `bookings` row per occurrence would be needed; slot generation lives in a shared module).
- Owner builds Rust services habitually (MoriNet: axum + sqlx + SQLite/WAL + mdBook server; SaussuNet: Rust workspace, watched-source pipeline). A Rust single-binary + SQLite stack matches proven in-house patterns.
- CalDAV interop is the riskiest surface: provider quirks (iCloud rate limits, Google CalDAV deprecation/marking, Nextcloud variants), timezones (VTIMEZONE, UTC handling), ETag/If-Match concurrency, busy/free via REPORT vs GET+expand.
- Environment: Linux dev box; deploy targets include personal VPS (Tailscale), likely Pi-class hardware.

## Constraints

- **Tech**: Single static binary, embedded SQLite — no runtime dependencies (no Node, no external DB) — because "run it on anything" is a core requirement, not a nice-to-have.
- **Protocol**: Calendar integration exclusively via CalDAV (RFC 4791 + related) — chosen to cover all major providers with one integration.
- **Dependencies**: Prefer few, well-maintained crates; SMTP for email (no proprietary email APIs).
- **License**: MIT (matching CloudMeet's reference spirit and self-hosting audience).

## Key Decisions

| Decision | Rationale | Outcome |
|----------|-----------|---------|
| Fresh build, CloudMeet as feature reference | CloudMeet is welded to Cloudflare Workers/D1/KV; porting costs as much as fresh build and CalDAV must be written from scratch either way | — Pending |
| Single static binary + SQLite | "Run it on anything": copy one file, run anywhere (systemd, Pi, container) | — Pending |
| CalDAV read busy/free + write booked events | Booking must respect and appear in the real calendar; two-way sync and RRULE deferred | — Pending |
| CalDAV only (no native Google/MS APIs) | One integration covers Google/iCloud/Fastmail/Nextcloud/Radicale; avoids per-provider OAuth app registration | — Pending |
| Single host per instance | Keeps auth, data model, credential handling simple (like CloudMeet) | — Pending |
| Email via plain SMTP | Portable; no dependency on Emailit or similar SaaS | — Pending |
| Video links as configurable URLs | Jitsi/Meet/Teams/custom without API integrations | — Pending |
| No recurring meetings in v1 | Matches CloudMeet's deliberate scope choice; RRULE is a large complexity sink | — Pending |
| Admin password from config (OIDC later) | Minimal auth surface for single-host self-hosting | — Pending |
| Google = bridge-only in v1 (CAL-07) | Google CalDAV requires XOAUTH2 since 2025 (basic auth dead); bridge (vdirsyncer/DavX5) keeps the no-per-provider-OAuth stance; native XOAUTH2 deferred to V2-05. Default applied after clarify timeout, user may override | — Pending |
| Vertical MVP phase structure | Get a working end-to-end booking early; research build-order adapted into vertical slices. Default applied after clarify timeout, user may override | — Pending |
| Stack: Rust (axum 0.8 + sqlx 0.9 bundled SQLite + hand-rolled CalDAV client on reqwest/quick-xml + icalendar + lettre + askama/htmx/rust-embed, musl static) | Research verified live 2026-11-20: caldav-rs/dav-client gone from crates.io → thin hand-rolled client is pragmatic default; owner-proven axum/sqlx/SQLite patterns; best iCal ecosystem; truly static SQLite | — Pending |

## Evolution

This document evolves at phase transitions and milestone boundaries.

**After each phase transition** (via `/gsd-transition`):
1. Requirements invalidated? → Move to Out of Scope with reason
2. Requirements validated? → Move to Validated with phase reference
3. New requirements emerged? → Add to Active
4. Decisions to log? → Add to Key Decisions
5. "What This Is" still accurate? → Update if drifted

**After each milestone** (via `/gsd-complete-milestone`):
1. Full review of all sections
2. Core Value check — still the right priority?
3. Audit Out of Scope — reasons still valid?
4. Update Context with current state

---
*Last updated: 2026-11-22 after Phase 1 (Walking Skeleton) completion*
