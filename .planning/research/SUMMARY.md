# Project Research Summary

**Project:** Bookie — self-hosted Calendly alternative (CalDAV-only meeting scheduler, single static binary + SQLite)
**Domain:** Self-hosted meeting scheduling / calendar integration (CalDAV client + booking engine + transactional web app)
**Researched:** 2026-11-20
**Confidence:** HIGH (all four research docs verified against live crates.io/docs.rs, RFCs, provider docs, and three shipping prior-art systems: calrs, CloudMeet, OpenCalendar)

## Executive Summary

Bookie is a calendar-integration-heavy transactional web app, not a CRUD app. The research consensus across all four documents is that products in this domain are built around one industry-standard seam: a **pure availability engine** (rules ∩ weekly hours ∩ buffers ∩ busy intervals → open slots, no I/O), isolated from a **CalDAV integration layer** behind a `CalendarProvider` trait, with a **transactional booking service** as the only writer (DB unique constraint as the double-booking arbiter) and a **durable outbox** for all side effects (calendar write, emails, reminders). calrs, CloudMeet, and OpenCalendar all converged on this shape independently — it is not a guess.

The recommended stack is **Rust**: axum 0.8 + sqlx 0.9 (bundled SQLite) + a hand-rolled CalDAV client on reqwest + quick-xml + icalendar + lettre SMTP + askama/htmx/rust-embed for the UI, shipped as musl static binaries (x86_64 + aarch64). Rust wins over Go on three concrete grounds: the owner's proven in-house axum/sqlx/SQLite patterns, the materially better iCal/CalDAV ecosystem (`icalendar` 0.17), and first-class static SQLite embedding. Notably, the ready-made CalDAV crates are effectively gone (`caldav-rs` and `dav-client` are 404 on crates.io), which makes the thin hand-rolled client (~500–800 LOC) the pragmatic default rather than a NIH preference.

The dominant risk is **CalDAV provider interop**, not throughput: iCloud rate limits (~1 req/s, 403-as-throttle), Google and iCloud rejecting `free-busy-query`, ETag quoting/weak-ETag 412 loops, discovery behind reverse proxies, and DST/timezone correctness (the single most-reported bug class in scheduling apps). Every one of these has a documented mitigation — fail-closed busy fetching, `calendar-query` + client-side RRULE expansion as the primary busy path, verbatim ETag handling, UTC storage + host-zone wall-clock math — and each is assigned to a phase below. The one genuinely open strategic question is **Google CalDAV auth**: basic auth is dead since March 2025 and Google now requires XOAUTH2 bearer tokens, which partially contradicts the "CalDAV only, no per-provider OAuth app registration" project decision. This must be decided during requirements scoping (see Open Questions).

## Key Findings

### Recommended Stack

Rust on tokio, chosen for owner-proven patterns, the best-in-class `icalendar` crate, and first-class static SQLite linking. All ~50 crate versions were verified live on 2026-11-20; the notable version events are sqlx 0.9 (May 2026 breaking release — adopt directly on greenfield, one-time port from the owner's 0.8 patterns) and the disappearance of the two main CalDAV crates, which settles the client strategy toward hand-rolling. Full details in [STACK.md](STACK.md).

**Core technologies:**
- **axum 0.8.9 + tower-http 0.7** — HTTP layer (booking page, dashboard, JSON API) — owner-proven, lightweight, tower-standard
- **sqlx 0.9.1 (bundled SQLite)** — data layer + embedded migrations — static SQLite C amalgamation → truly dependency-free ELF; binary self-migrates at startup
- **Hand-rolled CalDAV client: reqwest 0.13 + quick-xml 0.42 + icalendar 0.17** — discovery, REPORT, PUT/ETag — the live crate options (libdav, fast-dav-rs) hide the request layer where provider quirks must be controlled; keep behind a `CalendarProvider` trait so they can be swapped in
- **lettre 0.11 (rustls)** — SMTP with .ics attachments — standard Rust mail crate, fits all-rustls static build
- **askama 0.16 + htmx 4 (vendored) + rust-embed** — server-rendered UI with zero JS build step — matches the single-binary constraint
- **chrono + chrono-tz** — one IANA tz stack compiled into the binary — correct on a Pi with no tzdata package
- **rustls + `webpki-roots` everywhere, musl targets** — no OpenSSL, no system files; `FROM scratch` containers and any-distro binaries

### Expected Features

The 2026 market splits into SaaS platforms (Calendly et al., all team/sales features) and self-hosted schedulers where the booking core is commoditized; Cal.com went closed-source in April 2026, validating the trustworthy-minimal-self-hosted niche. Bookie's closest peer is **calrs** (Rust, single binary, CalDAV) — Bookie wins on simplicity and documented CalDAV interop quality, not feature count. Full matrix in [FEATURES.md](FEATURES.md).

**Must have (table stakes):**
- Public booking page with slot picker + visitor tz auto-detect — the product itself
- Availability engine: weekly hours ∩ overrides ∩ CalDAV busy ∩ buffers ∩ min-notice ∩ window — Calendly's #1 selling point
- CalDAV busy read (`calendar-query` + client-side RRULE expansion — **not** `free-busy-query`, broken on iCloud/Google) + write-back with ETag discipline
- Double-booking prevention with **fail-closed** semantics — a page offering a clashing slot is broken on sight
- Timezone correctness (store local+zone, DST-safe slot grid) — trust-destroying if wrong
- Event types with per-event rules (buffer / min notice / window / custom hours — CloudMeet parity)
- Confirmation/cancellation emails with .ics attachment; tokenized reschedule/cancel links; reminder emails (Calendly paywalls these — free reminders are a wedge)
- Single-admin dashboard; single static binary + SQLite + `/healthz`

**Should have (competitive):**
- Single static binary deploy story — the deploy IS the marketing (beats Cal.diy/OpenCalendar Docker+Postgres)
- Per-provider interop quality + documented matrix (iCloud/Fastmail/Nextcloud/Radicale) — most tools "say CalDAV and break on iCloud"
- CalDAV sync cache + stale-refresh (calrs pattern) — fast pages, survives provider downtime
- Availability troubleshooter ("why is this slot unavailable?") — must be designed into the engine as reason codes from day one, cheap now / rewrite later
- ICS read-only feed (v1.x), webhooks + REST API (v1.x), email template live preview

**Defer (v2+):**
- Recurring RRULE bookings — largest complexity sink in the domain, deliberately out of scope
- OIDC SSO, multi-calendar-per-host, invitee calendar overlay, i18n
- Anti-features locked out: teams/round-robin, multi-tenancy, payments, native Google/MS Graph APIs, SMS, polls, CAPTCHA services, AI features

### Architecture Approach

One binary, five layers with hard boundaries: HTTP (axum route groups) → booking domain service (the only writer of `bookings`) → pure availability engine (no I/O, injected clock) → CalDAV client behind a `CalendarProvider` trait → SQLite (WAL, embedded migrations), plus a scheduler loop with two triggers (in-process tokio interval + `POST /api/cron/run` gated by a **required** `CRON_SECRET` — CloudMeet's optional-secret footgun). The key property: the riskiest component (CalDAV) and the densest logic component (availability) are decoupled, so they build in parallel against the trait boundary. Full detail in [ARCHITECTURE.md](ARCHITECTURE.md).

**Major components:**
1. **Availability engine (pure)** — `(rules, hours, overrides, busy intervals, clock) → Vec<OpenSlot>` with reason codes; the most testable unit; one shared module serves page render and API (never two paths that disagree)
2. **Booking service** — slot claim in one `BEGIN IMMEDIATE` transaction; **partial unique index on (event_type_id, start_utc) WHERE status active** is the double-booking arbiter; issues ≥128-bit reschedule/cancel tokens
3. **CalDAV client layer** — RFC 6764 discovery, `calendar-query` primary + `calendar-multiget` fallback, client-side RRULE expansion (DTSTART-anchored, EXDATE/RECURRENCE-ID aware), PUT/DELETE with verbatim ETag handling
4. **Fail-closed busy cache** — TTL'd `busy_cache` rows for page renders + live re-check of the exact target window inside the claim path; calendar unreachable ⇒ no slots, never stale-open
5. **Durable outbox + scheduler loop** — calendar write, emails, reminders are SQLite rows with retry/backoff; booking stays confirmed on calendar-write failure (DB is source of truth for slot occupancy) with visible dashboard warning + reconciliation by UID prefix
6. **Email layer** — lettre + embedded templates, outbox-driven, never inline in the request
7. **Dashboard + admin auth** — argon2 config password, tower-sessions, CRUD for event types/availability/calendars/templates

**Data model anchors:** bookings store `local_start + zone_id` as truth with derived UTC; `busy_cache` is disposable; `email_outbox`/`calendar_jobs` carry status+attempts+next_retry_at; `caldav_href`/`etag` stored per booking for precise cancel/reschedule.

### Critical Pitfalls

Top items from [PITFALLS.md](PITFALLS.md) (11 critical pitfalls fully documented, each with phase mapping and verification tests):

1. **Storing bookings as fixed UTC instants** — the most-reported bug class in scheduling (Cal.com backlog). Store local wall-clock + IANA zone, derive UTC; emit VEVENT with `TZID`, never `Z`. Lock with DST-transition + cross-zone test suite in the time-model phase.
2. **DST gap/ambiguous local times** — spring-forward slots that don't exist, fall-back duplicates. Written policy: exclude gap/ambiguous slots at generation; test EU/US transitions + Asia/Kolkata half-hour zone.
3. **Double-booking check-then-act race** — invisible in single-user testing. Partial unique index in the schema from day one + check inside the same `BEGIN IMMEDIATE` transaction; verify with a 20-parallel-request test asserting exactly 1 winner.
4. **Assuming `free-busy-query` works** — Google explicitly doesn't implement it, iCloud returns 400. Primary path is `calendar-query` + client-side expansion with TRANSP filtering; probe `supported-report-set`; fail closed on fetch failure.
5. **Google CalDAV requires XOAUTH2** — basic auth dead since March 2025; contradicts the "no per-provider OAuth" decision. Must be an explicit decision (see Open Questions), not a discovered bug.
6. **Recurrence expansion on read** — Bookie never writes RRULEs but must expand *others'* recurrences to compute busy time; phantom busy blocks (Cal.com #30195: 16 failed bookings/30 days). DTSTART-anchored expansion, EXDATE value-form matching, occurrence caps.
7. **ETag mishandling** — unquoted/weak ETags → permanent 412 loops or silent overwrites. Store verbatim, `If-None-Match: *` on create, never send weak tags in `If-Match`, wiremock tests for the quoting matrix.

## Implications for Roadmap

The build order from ARCHITECTURE.md (dependency-driven) and the phase mapping from PITFALLS.md (P1–P7) converge on the same sequence. Suggested phase structure:

### Phase 1: Foundation — Schema, Config, Time Model
**Rationale:** Everything rests on the DB and the time model; the timezone pitfall family is the #1 bug class and must be locked before any slot logic exists. No network needed — pure local work.
**Delivers:** sqlx 0.9 migrations (all tables incl. partial unique index, outbox, tokens — schema ceremony now, even for later phases), TOML+env config loading, argon2 password hashing, UTC+zone storage helpers with DST gap/ambiguity policy.
**Addresses:** timezone correctness, minimum schema groundwork for every later feature.
**Avoids:** Pitfall 1 (UTC-instant storage), Pitfall 2 (DST policy) — retrofitting the unique index or time model after data exists is migration pain.

### Phase 2: Availability Engine (pure)
**Rationale:** Highest logic density, zero external risk, fully testable with injected busy intervals and clock. The industry-consensus seam — build it hard and early.
**Delivers:** `compute_slots()` pure function (weekly hours ∩ overrides ∩ busy ∓ buffers ∩ min-notice ∩ window), reason-coded slot rejection (troubleshooter groundwork), DST-safe wall-clock slot grid in host zone.
**Uses:** chrono/chrono-tz, plain Rust — no I/O imports from caldav/ or db/.
**Implements:** Pattern 1 (pure availability engine).

### Phase 3: CalDAV Client (read path)
**Rationale:** Riskiest component with the longest tail of provider quirks — start early even though the engine doesn't need it; runs parallel to Phase 2 against the trait boundary. **This phase must resolve the Google XOAUTH2 decision.**
**Delivers:** `CalendarProvider` trait + real impl: discovery chain with step-level errors, `calendar-query` + multiget fallback, client-side RRULE expansion (EXDATE/RECURRENCE-ID), TRANSP handling, busy cache with TTL + backoff/jitter, fail-closed error semantics. wiremock fixtures + local Radicale/Nextcloud matrix tests.
**Uses:** reqwest + quick-xml + icalendar (STACK.md hand-rolled strategy).
**Avoids:** Pitfalls 4, 5, 6, 8, 11 (REPORT variance, Google auth, rate limits, recurrence expansion, discovery/proxy traps).

### Phase 4: Booking Engine (transactional claim)
**Rationale:** The double-booking guard is the product's credibility; it depends on schema (P1) + engine (P2) and is testable against SQLite with a fake `CalendarProvider` — no real CalDAV needed.
**Delivers:** claim transaction under `BEGIN IMMEDIATE` (re-validate rules, live re-check hook, overlap check, unique-index insert → 409 SlotTaken), token issuance (≥128-bit, scoped, expiring), idempotency key on the booking form.
**Implements:** Pattern 2 (unique-constraint slot claim) + Pattern 3 (claim-time re-check).
**Avoids:** Pitfall 9 (check-then-act race) — verified by 20-way parallel booking test.

### Phase 5: Public Booking Flow (HTTP)
**Rationale:** First end-to-end visitor experience; wires Phases 2–4 together. A calendar-blind booking already works at this point if Phase 3 lags.
**Delivers:** `/host/:slug` slot page (SSR + htmx), tz auto-detect with visible override, booking form + validation, `/api/slots` + `/api/book`, rate limiting on public routes, "no slots" state distinction (unavailable vs fully booked vs rules-exclude).
**Addresses:** booking page, event types display, video-link config, form fields.

### Phase 6: Email + Outbox + Scheduler Loop
**Rationale:** Side effects must never block or corrupt bookings; the loop is also the home for cache refresh and reminders, so build it once here.
**Delivers:** lettre sender + embedded templates with .ics attachment, `email_outbox` drain with backoff, confirmation/cancellation emails, reminder emails (idempotent via `sent_at` claims), dual triggers (in-process tick + `/api/cron/run` with required secret), mail deliverability baseline (:587, SPF/DKIM/DMARC docs).
**Implements:** Pattern 4 (durable outbox).
**Avoids:** Pitfall 10 partially (email half-states), inline-SMTP anti-pattern.

### Phase 7: CalDAV Write-Back + Saga
**Rationale:** Write path lands after the outbox exists; it is the last piece of the booking promise ("appears on the host's calendar").
**Delivers:** `calendar_put_event`/delete/update jobs, `If-None-Match: *` create + verbatim-ETag `If-Match` updates, 412 re-read-retry, href/etag persistence, compensation posture (booking stays confirmed, visible warning, reconciliation job by `bookie-` UID prefix), reschedule/cancel token pages updating the CalDAV event in place.
**Avoids:** Pitfalls 7, 10 (ETag loops, split-brain) — kill-at-each-step chaos tests.

### Phase 8: Dashboard + Admin Hardening
**Rationale:** Manages things that already work; last per build order.
**Delivers:** single-admin login (argon2 + tower-sessions), event-type/availability/calendar/template CRUD, calendar connection test button with step-level errors, booking management list, troubleshooter view over reason codes, security hardening (token expiry/single-use, SSRF private-range flag, session cookie flags, login rate limit).

### Phase 9: Packaging & Deploy
**Rationale:** The deploy story is the marketing; verify the "copy one file, run anywhere" claim as an acceptance gate, not an afterthought.
**Delivers:** musl static builds (x86_64 + aarch64), `FROM scratch` container with bundled tzdata, systemd + deploy docs (DB on local disk warning — WAL breaks on NFS), health endpoint distinguishing process-up from calendar-reachable, backup guidance.
**Avoids:** Pitfall family P7 (musl DNS, tzdata-in-container, WAL-on-NFS corruption).

### Phase Ordering Rationale

- **Time model before slot logic (1→2):** DST/zone bugs corrupt everything downstream and are the most expensive to retrofit (Pitfalls 1–3).
- **Engine and CalDAV client in parallel (2 ∥ 3):** the trait boundary decouples the riskiest component from the densest one — the single most valuable property of the architecture; the fake `CalendarProvider` also decouples Phase 4 from Phase 3's long quirk tail.
- **Unique index + outbox tables created in Phase 1 schema** even though the saga lands in Phases 6–7: retrofitting the double-booking index after data exists is migration pain.
- **Write-back after outbox (7 after 6):** the compensation path *is* the outbox; building write-back without it forces inline side effects (anti-pattern 3).
- **Dashboard last:** it is CRUD over working subsystems; nothing blocks on it.

### Research Flags

Phases likely needing deeper research during planning:
- **Phase 3:** Google XOAUTH2 decision + implementation surface (provider policy changes; re-verify at implementation); iCloud/Fastmail live-account manual test matrix cannot be fully automated.
- **Phase 7:** ETag/412 reconciliation edge cases against real servers (Stalwart/Thunderbird rewrite behavior) — wiremock covers quoting, not semantics.
- **Phase 9:** musl DNS/static-linking verification on target hardware (glibc-older VPS, alpine container) — documented practice but environment-specific.

Phases with standard patterns (skip research-phase):
- **Phase 1:** sqlx migrations + config loading — well-documented, owner-proven.
- **Phase 2:** pure function with injected clock — deterministic unit tests, no external unknowns.
- **Phase 4:** SQLite `BEGIN IMMEDIATE` + unique index — textbook, and SQLite's single-writer lock makes it simpler than the Postgres equivalents.
- **Phase 8:** session auth + CRUD — standard axum/tower-sessions patterns.

## Open Questions / Decision Points

**D1 — Google CalDAV auth (blocks Phase 3 scoping; decide during requirements).** Research found Google CalDAV now requires OAuth 2.0 / XOAUTH2 bearer tokens — basic auth and app passwords are dead for all accounts since March 14, 2025. This partially contradicts the PROJECT.md decision "CalDAV only — avoids per-provider OAuth app registration": the protocol is unified, but Google's *auth* is not. Options:
- **(a) Implement XOAUTH2 for Google:** plain reqwest against Google's token endpoint (no SDK), config surface for client_id/secret + redirect URI, encrypted refresh-token storage, `invalid_grant` → "reconnect needed" dashboard state. Cost: extra config UX + token lifecycle code + data-model change (token storage).
- **(b) Document Google as bridge-only** (vdirsyncer/DavX5-style bridge syncing into a CalDAV server Bookie can password-auth against), stated up front in the README. Cost: weaker out-of-box story for the largest calendar provider; many self-hosted tools (e.g. imap-mcp) made exactly this cut.
Either way: the connection UI must test credentials immediately (PROPFIND the calendar-home) because Google's failure mode is an opaque 401 loop. Do not leave implicit — this is how it becomes a filed bug.

**D2 — Busy freshness model: cache-with-staleness vs live-per-pageview.** FEATURES.md flags these as conflicting; pick the calrs cache + stale-refresh model and commit (mixing causes stale-slot bugs; live-per-pageview hits iCloud's ~1 req/s limit).

**D3 — Token scheme specifics** (HMAC vs random, expiry policy, single-use vs reusable for reschedule): must be designed before email templates, since templates embed the links.

**D4 — Reminder scheduler:** in-process interval loop (leaner, crash-safe with SQLite state) vs tokio-cron-scheduler — research leans interval loop; confirm during planning.

## Confidence Assessment

| Area | Confidence | Notes |
|------|------------|-------|
| Stack | HIGH | All versions verified live on crates.io/docs.rs 2026-11-20; CalDAV client strategy MEDIUM-HIGH (hand-roll vs libdav trade-off, trait keeps both open) |
| Features | HIGH | Competitor matrices from vendor docs + 2026 comparisons; three shipping self-hosted peers as ground truth |
| Architecture | HIGH | Validated against three prior-art systems with the same converged shape; RFC 4791/6764-grounded protocol surface |
| Pitfalls | HIGH | Backed by public bug reports (Cal.com issues, python-caldav, tududi), provider docs, RFCs; phase mapping itself MEDIUM (no roadmap yet) |

**Overall confidence:** HIGH

### Gaps to Address

- **Google XOAUTH2 decision (D1):** unresolved by design — belongs to requirements scoping; re-verify Google policy at implementation time (provider policy drifts).
- **Live-provider manual testing:** automated tests cover Radicale/Nextcloud + wiremock fixtures; iCloud/Fastmail/Google behavior needs a documented manual checklist with real accounts (Phase 3 exit criterion).
- **sqlx 0.9 breaking surface:** owner's 0.8 patterns need a one-time port (`SqlSafeStr`, `sqlx.toml`, `Migrate` trait); small but plan it into Phase 1.
- **Email deliverability on VPS IPs:** port 25 blocked / no reputation is near-universal; deploy docs must mandate :587 authenticated submission + SPF/DKIM/DMARC — verify with mail-tester ≥8/10 before launch.
- **Encrypted-at-rest for CalDAV creds:** research accepts plaintext-with-0600 as interim (opaque-bytes column from day one); decide encryption timing in the hardening phase.

## Sources

### Primary (HIGH confidence)
- crates.io / docs.rs live API checks for ~50 crates (2026-11-20) — versions, dates, removals (`caldav-rs`, `dav-client` 404)
- sqlx CHANGELOG (0.9.0 breaking release, MSRV 1.94); Rust 1.100.0 release notes; htmx v4.0.2 release
- RFC 4791 (CalDAV), RFC 6764 (well-known discovery), RFC 5545 (iCalendar); Google CalDAV dev docs ("all reports except free-busy-query are implemented"); Google Workspace OAuth transition timeline
- calrs (Rust/axum/sqlx/CalDAV — closest architectural analog), OpenCalendar (claim/outbox/fail-closed posture), CloudMeet (feature/route reference, CRON_SECRET pattern)
- PROJECT.md (owner context, constraints, decisions)

### Secondary (MEDIUM confidence)
- Cal.com/cal.diy issue backlog (#30195, #23492, #1203, #13491, #10189) — timezone/recurrence bug patterns
- python-caldav #751, tududi #1778, davx5 #996, outlookcaldavsynchronizer #442 — ETag failure modes
- Nylas / Truto iCloud interop writeups (rate limits, 403-as-throttle); cjarnesen/icloud-caldav-freebusy empirical matrix
- 2026 competitor surveys (Calendly, Zcal, SavvyCal, Cal.diy, OpenCalendar); sqlite.org WAL/NFS docs; OWASP SSRF guidance

### Tertiary (LOW confidence)
- Cal.com internal architecture specifics — general ecosystem knowledge, MEDIUM at best; used only as corroboration, not as a design driver
- libdav / fast-dav-rs long-term maintenance trajectory — single-source judgment, mitigated by the trait seam

---
*Research completed: 2026-11-20*
*Ready for roadmap: yes*
