# Architecture Research

**Domain:** Self-hosted meeting scheduler (Calendly alternative) — single static binary, embedded SQLite, CalDAV integration
**Researched:** 2026-11-20
**Confidence:** HIGH (validated against three shipping prior-art systems: calrs (Rust/axum/SQLite/CalDAV — closest analog), CloudMeet (feature reference), OpenCalendar (booking-claim/outbox patterns); CalDAV protocol details against RFC 4791/6764 and a production PHP CalDAV client)

> **CORRECTION 2026-11-20 (Phase 1 planning, locked by TIME-01/D-07):** the booking
> schema sketches below use `start_utc`/`end_utc` as the unique-index key. The LOCKED
> storage model is the inverse: **`local_start` (naive wall-clock TEXT) + `zone_id`
> (IANA) are the source of truth; `utc_start`/`utc_end` are derived columns written at
> insert — never the reverse.** The double-booking arbiter is therefore
> `ux_bookings_slot ON bookings(event_type_id, local_start) WHERE status IN
> ('pending','confirmed')`. Every occurrence of `start_utc`/`end_utc` as a storage or
> index key below is superseded by this note; the race-mechanics (partial unique index
> + BEGIN IMMEDIATE claim tx, constraint violation → 409) are unchanged.
> Authoritative implementation: `01-01-PLAN.md` Task 2 + `01-SKELETON.md`.

## Standard Architecture

Meeting schedulers across the ecosystem (Cal.com, CloudMeet, calrs, OpenCalendar, LibreBooking) converge on the same shape: a **slot-computation core** that is a pure function of (rules, weekly hours, buffers, busy intervals) → open slots, kept strictly separate from an **integration layer** that fetches busy intervals from the calendar and writes confirmed events back, with a **transactional booking service** in between that is the only place double-booking can be prevented, and an **async side-effect layer** (email, reminders, calendar write-back) that must never block or corrupt the booking itself.

### System Overview

```
┌──────────────────────────────────────────────────────────────────────┐
│                     Bookie — single static binary                    │
│                                                                      │
│  ┌────────────────────────── HTTP Layer (axum) ────────────────────┐  │
│  │  public routes          dashboard routes        API routes      │  │
│  │  /host/:slug            /dashboard/*            /api/*          │  │
│  │  /host/:slug/book       /dashboard/login        (slots, book,   │  │
│  │  /b/:token (resched/                          cancel, health)   │  │
│  │   cancel link)                                                  │  │
│  │  static assets embedded (include_dir / rust-embed)              │  │
│  └──────────┬──────────────────┬──────────────────┬────────────────┘  │
│             │                  │                  │                   │
│  ┌──────────▼──────┐  ┌────────▼────────┐  ┌─────▼──────────────┐    │
│  │ Availability    │  │ Booking Domain  │  │ Email Layer        │    │
│  │ Engine (pure)   │  │ Service         │  │ templates + SMTP   │    │
│  │ rules+hours+    │  │ tx claim,       │  │ + outbox rows in   │    │
│  │ buffers+busy    │  │ unique-slot     │  │   SQLite           │    │
│  │ → open slots    │  │ constraint      │  └─────┬──────────────┘    │
│  └──────────▲──────┘  └────────┬────────┘        │                   │
│             │ busy intervals   │                 │ send + retry      │
│  ┌──────────┴──────────────────▼────────┐        │                   │
│  │        CalDAV Client Layer           │  ┌─────▼──────────────┐    │
│  │ well-known discovery → principal →   │  │ Scheduler Loop     │    │
│  │ calendar-home → collection list →    │  │ (tokio interval):  │    │
│  │ REPORT free-busy / calendar-query,   │  │ reminders, outbox  │    │
│  │ PUT/DELETE events, ETag/If-Match     │  │ drain, cache refresh│   │
│  └──────────────────┬───────────────────┘  └────────────────────┘    │
│                     │                                                │
│  ┌──────────────────▼─────────────────────────────────────────────┐  │
│  │  Config + Secrets (config file + env): admin pw hash, CalDAV  │  │
│  │  creds, SMTP creds, session secret, cron secret               │  │
│  └────────────────────────────────────────────────────────────────┘  │
│                                                                      │
│  ┌────────────────────────────────────────────────────────────────┐  │
│  │  SQLite (WAL mode, sqlx, embedded migrations)                  │  │
│  │  event_types · availability_rules · bookings · calendar_conns  │  │
│  │  busy_cache · booking_tokens · email_outbox · reminders        │  │
│  └────────────────────────────────────────────────────────────────┘  │
└──────────────────────────────────────────────────────────────────────┘
                    │ CalDAV (HTTPS)                │ SMTP (TLS)
              ┌─────▼──────┐                  ┌─────▼─────┐
              │ CalDAV     │                  │ SMTP      │
              │ server(s)  │                  │ provider  │
              └────────────┘                  └───────────┘
```

### Component Responsibilities

| Component | Responsibility | Typical Implementation (Rust fit) |
|-----------|----------------|-----------------------------------|
| HTTP layer / routing | Serve public booking pages at `/host/:slug`, dashboard behind admin session, JSON API for slot fetch + booking actions; static asset serving | axum router with route groups; `rust-embed`/`include_dir` for embedded assets; server-side session cookie (HMAC-signed) for admin |
| Availability engine | **Pure function**: `(event_type rules, weekly hours, overrides, buffers, min-notice, booking window, busy intervals) → Vec<OpenSlot>`. No I/O, no clock injection-free (clock passed in) | Plain Rust module over `chrono-tz`; the single most testable unit in the system; same module serves page render and API (CloudMeet's `slots.ts` lesson: one shared slot module) |
| CalDAV client layer | Connection factory; discovery (`/.well-known/caldav` → `current-user-principal` → `calendar-home-set` → collection PROPFIND Depth 1); free/busy via `REPORT free-busy-query` with `calendar-query` fallback; event write-back `PUT {calendar}/{uid}.ics` with `If-None-Match: *`, update/delete with `If-Match` + ETag; 412 → re-GET → retry | `reqwest` (rustls) + `quick-xml` for PROPFIND/REPORT bodies + `icalendar` for VEVENT/VFREEBUSY; trait `CalendarProvider` so tests inject fakes (calrs pattern) |
| Booking domain service | The only writer of `bookings`. Claim slot in one SQLite transaction: re-validate rules, re-check local overlap, insert under **unique index on (start_utc, event_type)** so a second concurrent claim fails with constraint violation; issue reschedule/cancel tokens | sqlx transaction; `BEGIN IMMEDIATE` for write serialization in WAL; returns domain errors (`SlotTaken`, `OutsideWindow`, …) mapped to HTTP 409/422 |
| Email layer | Template rendering (confirmation, cancellation, reschedule, reminder) with per-event-type customization; SMTP send; **outbox pattern**: side effects are rows in SQLite, sent by scheduler with retry/backoff, never inline in the request path | `lettre` (SMTP/STARTTLS) + `minijinja` or handlebars templates embedded in binary |
| Scheduler loop | In-process `tokio::time::interval` tick: due reminders, outbox drain, optional busy-cache refresh; idempotent via status columns (`reminders.sent_at`, `outbox.status`) | tokio task spawned at startup; also exposed as `POST /api/cron/run?secret=…` for external-cron deployments (CloudMeet's CRON_SECRET pattern) — same code path, two triggers |
| Config + secrets | Single config file (TOML) + env overrides: admin password hash (argon2), CalDAV URL/user/password, SMTP settings, session secret, base URL, timezone default | `config` crate or figment + `argon2`; CalDAV/SMTP creds from env at minimum, optional at-rest encryption later |
| Data layer | SQLite in WAL mode, foreign keys ON, embedded migrations (sqlx-cli or `sqlx::migrate!`); busy-interval cache table | sqlx `SqlitePool`, `journal_mode=WAL`, `busy_timeout` |

## Recommended Project Structure

```
src/
├── main.rs               # wiring only: config load, pool init, migrations, router, scheduler spawn
├── config.rs             # config structs, env overrides, validation, secrets
├── http/
│   ├── mod.rs            # router assembly, shared AppState {pool, caldav, mailer, clock}
│   ├── public.rs         # /host/:slug, /host/:slug/book, /b/:token reschedule+cancel
│   ├── dashboard.rs      # /dashboard/* (event types, availability, calendars, emails)
│   ├── api.rs            # /api/slots, /api/book, /api/cancel, /api/health, /api/cron/run
│   └── middleware.rs     # admin session auth, rate limit on booking POSTs
├── availability/
│   ├── engine.rs         # pure slot computation (rules + busy → slots) — no I/O
│   ├── rules.rs          # rule types: weekly hours, buffers, min notice, window, overrides
│   └── tz.rs             # timezone math (store UTC, compute wall-clock in host tz)
├── caldav/
│   ├── client.rs         # HTTP + auth, PROPFIND/REPORT/PUT/DELETE primitives
│   ├── discovery.rs      # well-known → principal → calendar-home → collections
│   ├── freebusy.rs       # free-busy-query + calendar-query fallback → Vec<Interval>
│   ├── events.rs         # VEVENT build (video link, attendees, DESCRIPTION), PUT/ETag
│   └── mod.rs            # CalendarProvider trait + CalDAV impl + test fake
├── booking/
│   ├── service.rs        # claim/cancel/reschedule transactions, token issuance
│   └── error.rs          # domain errors → HTTP mapping
├── email/
│   ├── templates/        # embedded .jinja/.hbs templates
│   ├── render.rs         # template + per-event-type overrides
│   └── sender.rs         # lettre SMTP transport, outbox claim + retry
├── scheduler/
│   └── loop.rs           # tick: reminders, outbox drain; shared with /api/cron/run
├── db/
│   ├── migrations/       # SQL migrations
│   └── models.rs         # row structs + queries (or sqlx query_as inline)
└── static/               # embedded CSS/JS/images (rust-embed)
```

### Structure Rationale

- **`availability/` has zero imports from `caldav/` or `db/`:** the engine takes busy intervals as data. This is the calrs and CloudMeet shared lesson — slot generation lives in one pure module so it is testable before any network exists and identical between page render and API.
- **`caldav/` behind a trait:** provider quirks (iCloud rate limits, Google refusing `free-busy-query`) are quarantined here; tests inject a fake returning canned intervals. calrs validates this exact seam (`CalendarProvider` trait).
- **`booking/service.rs` is the only module allowed to insert bookings:** one place owns the double-booking guard and the compensation logic; HTTP handlers stay thin.
- **`scheduler/` shares code with the cron HTTP endpoint:** one `run_due_work()` function, two triggers — no logic duplication.

## Architectural Patterns

### Pattern 1: Pure Availability Engine

**What:** Slot computation is a pure function with injected clock and injected busy intervals. All calendar I/O happens before it; all persistence happens after it.
**When to use:** Always in this domain — it is the industry-consensus seam (calrs `compute_slots_from_rules()`, CloudMeet `slots.ts`, Cal.com's availability module).
**Trade-offs:** Requires a busy-interval cache/refresh strategy (see Pattern 3) because you no longer query the calendar inside the loop; in exchange you get deterministic tests and no network in the hot path.

```rust
// availability/engine.rs — no async, no I/O, fully unit-testable
pub fn compute_slots(
    event_type: &EventType,
    rules: &[WeeklyRule],
    overrides: &[DateOverride],
    busy: &[Interval],          // UTC intervals, already merged
    window: (NaiveDate, NaiveDate),
    now: DateTime<Utc>,
) -> Vec<OpenSlot>
// apply weekly hours in host tz -> candidate slots -> strip min-notice &
// booking window -> strip (busy ± buffers) -> snap to increment
```

### Pattern 2: Transactional Slot Claim with Unique Constraint (the double-booking guard)

**What:** The DB unique index — not application logic — is the final arbiter of who gets a slot. Claim runs in one `BEGIN IMMEDIATE` transaction: re-validate rules, check local overlap, insert. A concurrent claim gets a constraint violation → clean `409 SlotTaken`.
**When to use:** Every booking write. SQLite serializes writers anyway (one writer at a time in WAL), which makes this cheap and airtight for a single-host instance.
**Trade-offs:** Unique on `(event_type_id, start_utc)` covers same-event-type races; cross-event-type overlap (two 30-min types at :00 and a 1-hr type) needs an overlap re-check inside the same transaction — SQLite's single-writer lock makes that check race-free without advisory locks (OpenCalendar needs `pg_advisory_xact_lock` on Postgres; Bookie gets it free from SQLite).

```rust
let mut tx = pool.begin_immediate().await?;  // serialize writers
// 1. re-run rule validation against `now`  2. SELECT overlap check on confirmed bookings
sqlx::query("INSERT INTO bookings (...) VALUES (...)").execute(&mut *tx).await?;
// UNIQUE violation => SlotTaken(409)
tx.commit().await?;
// AFTER commit: enqueue calendar-write + email jobs in outbox (separate tx)
```

### Pattern 3: Fail-Closed Free/Busy with Short-TTL Cache + Re-check at Claim

**What:** Free/busy is fetched per slot-list request with a small cache (TTL ~60–120 s per calendar, keyed by calendar + date range, persisted in `busy_cache`), and **re-fetched for the exact requested slot window inside the claim transaction path** before insert. If a CalDAV fetch fails, show no slots (fail closed) rather than stale-open ones.
**When to use:** CalDAV round-trips are slow (discovery alone is ~4 XML requests) and iCloud rate-limits aggressively; you cannot hit the server on every page render, but you cannot book on stale data either.
**Trade-offs:** Staleness window between cached fetch and claim is closed by the claim-time re-check of just the target window (one cheap REPORT). If the re-check is impossible (server down), the booking fails with a retryable error — a visitor seeing "no slots" beats a double-booked host. OpenCalendar uses exactly this fail-closed + live-recheck-on-claim posture.

### Pattern 4: Durable Outbox for Side Effects (calendar write, emails)

**What:** Everything after the booking row — CalDAV `PUT`, confirmation email, reminders — is a row in `email_outbox` / `calendar_jobs` with `status`, `attempts`, `next_retry_at`. The scheduler loop claims due rows (`UPDATE ... WHERE status='pending' AND next_retry_at<=now`), executes, marks done or backs off.
**When to use:** SMTP and CalDAV fail routinely (network, rate limits, provider quirks). A booking must never be lost or silently half-done because an SMTP socket timed out.
**Trade-offs:** Slight delay on confirmation email (seconds, acceptable); in exchange: retries survive restarts, nothing is dropped, and status is observable from the dashboard. This is OpenCalendar's "durable outbox, claimed with SKIP LOCKED, retried with backoff" posture, adapted to SQLite.

**Compensation path (CalDAV write fails after DB insert):** the booking **stays confirmed** — it is the visitor's slot and the DB is the source of truth for slot occupancy. The `calendar_jobs` row retries with backoff (e.g. 1m, 5m, 15m, 1h, capped) and the dashboard surfaces a persistent "event not written to calendar" warning until it lands. Never auto-cancel the booking on calendar-write failure; never roll back the insert. On eventual success, store `caldav_href` + `etag` on the booking row so cancel/reschedule can `DELETE`/`PUT If-Match` the right resource. If the CalDAV event was written but the email failed: outbox retries the email independently — the two jobs are independent rows.

## Data Flow

### Booking Flow (the critical path)

```
Visitor opens /host/slug
    ↓
HTTP public handler
    ↓  event_type + rules from SQLite
    ↓  busy intervals: busy_cache (TTL 60-120s) ──miss/stale──▶ CalDAV REPORT
    ↓                                            free-busy-query (fallback:
    ↓                                            calendar-query + expand)
    ↓  availability engine (pure) → open slots
    ↓
Render slot list (SSR) ── visitor picks slot, submits form
    ↓
POST /api/book  {event_type, slot_start, name, email, attendees, notes, video}
    ↓
Booking service — BEGIN IMMEDIATE tx:
    1. re-validate rules vs now (min notice, window, hours)
    2. live re-check: CalDAV free-busy for [start-buffer, end+buffer]  ← fail ⇒ 503 retry
    3. overlap check on local confirmed bookings
    4. INSERT booking (status='confirmed', UNIQUE(event_type_id,start_utc)) ← violation ⇒ 409
    5. INSERT booking_tokens (reschedule + cancel, random 128-bit)
    6. INSERT outbox rows: calendar_put_event, email_confirmation, reminder(24h), reminder(1h)
    COMMIT
    ↓
Scheduler (or inline fast-path attempt):
    calendar_put_event → PUT {cal}/{uid}.ics If-None-Match:* → store href+etag
    email_confirmation → SMTP send
    on failure → backoff retry, dashboard warning flag
    ↓
Visitor gets confirmation page + email with /b/:token reschedule/cancel links
```

### Cancel / Reschedule Flow

```
/b/:token → validate token (single-use scope, booking must be active)
  cancel:  tx { booking.status='cancelled' } → outbox{ caldav_delete(href, If-Match etag),
           email_cancellation, cancel pending reminders }
  resched: re-run booking flow for new slot → outbox{ caldav_put If-Match, email_rescheduled }
```

### Reminder Flow

```
scheduler tick (every 60s) OR POST /api/cron/run (Bearer CRON_SECRET)
    ↓
SELECT bookings WHERE status='confirmed' AND reminder_24h_at <= now AND reminder_24h_sent_at IS NULL
    ↓  (same for 1h)
render + SMTP send → UPDATE reminder_*_sent_at (idempotent: NULL-check inside tx)
```

### Key Data Flows

1. **Slot listing (read path):** rules + cached busy → pure engine → slots. CalDAV is touched at most once per TTL per calendar; page renders never block on more than one REPORT.
2. **Booking (write path):** everything funnels through one SQLite transaction; the unique index is the arbiter; all external effects are deferred to the outbox.
3. **Calendar reconciliation (background):** stored `caldav_href`/`etag` per booking enables precise PUT/DELETE on reschedule/cancel; ETag mismatch (412) → GET current → re-apply → retry once.

## Data Model Sketch

```sql
event_types (
  id, slug UNIQUE, name, description, duration_min,
  slot_increment_min, buffer_before_min, buffer_after_min,
  min_notice_min, booking_window_days,
  video_mode TEXT,            -- none | jitsi | meet | teams | custom
  video_url, email_subject_tpl, email_body_tpl, active
)
availability_rules (
  id, event_type_id FK NULL,  -- NULL = global default
  day_of_week INT,            -- 0=Sun..6=Sat, in host timezone
  start_hhmm, end_hhmm
)
date_overrides ( id, event_type_id, date, kind TEXT /*blocked|custom*/, start_hhmm, end_hhmm )
calendar_connections (
  id, base_url, username, password_enc,   -- at-rest encrypted or env-sourced
  discovered_home, enabled, last_sync_at, last_error
)
calendars ( id, connection_id FK, url, display_name, check_busy BOOL )
busy_cache ( id, calendar_id FK, range_start, range_end, fetched_at, intervals_json )
bookings (
  id, event_type_id FK, start_utc, end_utc, timezone,
  attendee_name, attendee_email, attendees_json, notes, video_url,
  status TEXT,                -- pending | confirmed | cancelled
  caldav_href, caldav_etag, caldav_calendar_id,
  reminder_24h_at, reminder_1h_at, reminder_24h_sent_at, reminder_1h_sent_at,
  created_at, cancelled_at
)
  UNIQUE INDEX (event_type_id, start_utc) WHERE status IN ('pending','confirmed')
booking_tokens ( id, booking_id FK, kind TEXT /*resched|cancel*/, token_hash UNIQUE, used_at )
email_outbox (
  id, booking_id FK, kind TEXT /*confirm|cancel|resched|reminder|cal_write*/,
  status TEXT /*pending|done|dead*/, attempts, next_retry_at, last_error, sent_at
)
```

Notes: bookings store UTC instants + the host timezone string; all wall-clock math happens in the engine. Partial unique index is the double-booking guard (SQLite supports `WHERE` on partial indexes). `busy_cache` is disposable — safe to wipe on demand.

## Build Order (dependency-driven)

The single most valuable property of this architecture is that **the riskiest component (CalDAV) and the most business-logic-heavy component (availability) are decoupled**, so they can be built in parallel against the trait boundary:

1. **DB schema + migrations + config loading** — everything else rests on it. No network needed.
2. **Availability engine (pure)** — fully testable now with injected busy intervals and injected clock. Highest logic density, zero external risk. Do it second, test it hard (DST edges, buffers, min-notice, week wrap).
3. **CalDAV client layer** — discovery, free-busy (both REPORT variants), PUT/DELETE/ETag. Testable against a local Radicale/Baïkal container. Longest tail of provider quirks; start early even though the engine doesn't need it yet.
4. **Booking service** — transactional claim + tokens, tested against SQLite with a fake `CalendarProvider`. Depends on (1)+(2); the fake decouples it from (3).
5. **HTTP public routes** — `/host/:slug` + slot API + book endpoint wiring (2)+(3)+(4) together. First end-to-end booking possible.
6. **Email layer + outbox + scheduler loop** — templates, lettre sender, retry loop. Depends on booking rows existing.
7. **CalDAV write-back wired into outbox** — the `calendar_put_event` job, href/etag storage, compensation path.
8. **Dashboard + admin auth** — event types CRUD, availability editor, calendar connection test button, email template editor. Last because it manages things that already work.
9. **Reschedule/cancel token pages, reminders polish, hardening** (rate limits, health endpoint, cron endpoint).

Critical path: 1 → 2 → 4 → 5 gives a working (calendar-blind) booking system; 3 runs in parallel and plugs in at 5/7.

## Process Model: Reminders & Background Work

| | In-process scheduler tick | Cron-triggered HTTP endpoint (`/api/cron/run`) |
|---|---|---|
| How | `tokio::spawn` interval loop at startup (60 s) | External crontab/systemd timer `curl -X POST -H "Authorization: Bearer $CRON_SECRET" …/api/cron/run` every 5 min (CloudMeet's pattern) |
| Ops burden | Zero — "copy one binary, run" is fully honored | Requires the host to set up cron/systemd-timer; one more secret |
| Reliability | Tied to app uptime (fine — same process serves traffic anyway); one tick per process, no double-fire | Survives only if cron is configured; multiple app instances would each answer the endpoint (not a problem at one host) |
| Precision | 60 s granularity, no cold start | 5-min granularity typical |
| Failure mode | Silent stall of the loop = silent missed reminders | Missed cron tick visible in cron logs; endpoint returns counts |

**Recommendation: do both, one code path.** Ship the in-process tick as the default (it is what "single binary, no external services" demands), and expose `POST /api/cron/run` gated by a required (not optional — CloudMeet's footgun was making `CRON_SECRET` optional) secret for hosts that prefer external cron and want to run the app with the internal loop disabled (`scheduler_mode = "internal" | "external" | "both"`). Idempotency via `reminder_*_sent_at IS NULL` claims inside a transaction makes "both" safe.

## Scaling Considerations

Single-host by design (one admin, one CalDAV account). The realistic scale question is CalDAV latency and provider rate limits, not throughput.

| Scale | Architecture Adjustments |
|-------|--------------------------|
| 1 host, <10 bookings/day (the norm) | Everything above is sufficient; SQLite handles it with headroom |
| Busy page traffic (link went viral) | Busy-cache TTL absorbs slot-listing load; booking POSTs are the only uncached path; add naive per-IP rate limit on `/api/book` |
| Many calendars / long ranges | Chunk free-busy REPORTs per calendar and per week; iCloud rate limits demand backoff + caching more than anything else |

### Scaling Priorities

1. **First bottleneck:** CalDAV free-busy latency on page load (discovery + REPORT can take seconds). Fix: cache discovery results permanently (home/collection URLs rarely change), busy-cache TTL, parallel REPORTs per calendar.
2. **Second bottleneck:** iCloud rate-limiting repeated REPORTs. Fix: longer TTLs for far-future dates (this week: 60 s; next month: hours), retry with backoff, fail closed.

## Anti-Patterns

### Anti-Pattern 1: Calendar I/O inside the slot loop

**What people do:** Query CalDAV per candidate slot (or per day) inside the availability computation.
**Why it's wrong:** Page load becomes N×REPORT; iCloud rate-limits you into outage; the engine becomes untestable.
**Do this instead:** One free-busy fetch per calendar per visible range → merge into interval list → pure engine consumes intervals.

### Anti-Pattern 2: Application-level double-booking checks without a DB constraint

**What people do:** `SELECT` for overlap, then `INSERT` if free, in separate statements/transactions.
**Why it's wrong:** TOCTOU race — two visitors book the same slot between check and insert. This is the cardinal sin of scheduler clones.
**Do this instead:** Unique partial index on `(event_type_id, start_utc)` + `BEGIN IMMEDIATE` transaction; the constraint is the arbiter; map violation to 409.

### Anti-Pattern 3: Inline side effects in the booking request

**What people do:** During the booking POST: insert row, then PUT to CalDAV, then send SMTP, returning an error (or half-booking) if any step fails.
**Why it's wrong:** A slow/failing SMTP server fails bookings that were legitimately claimed; a rolled-back calendar write leaves the host's calendar and the DB disagreeing.
**Do this instead:** Commit the booking first (it is the claim), then outbox jobs with retry; calendar-write failure keeps the booking confirmed and raises a visible warning until retry succeeds.

### Anti-Pattern 4: Fail-open on calendar errors

**What people do:** If the free-busy REPORT fails, serve slots as if the calendar were empty.
**Why it's wrong:** The visitor books over an existing meeting — the exact failure the product exists to prevent.
**Do this instead:** Fail closed: "unavailable right now" page + log/dashboard error; retry on next request.

### Anti-Pattern 5: Storing local wall-clock times as the source of truth

**What people do:** Store `start_time = '2026-11-25 14:00'` in host-local time.
**Why it's wrong:** DST transitions (spring-forward slots that don't exist, fall-back duplicates) corrupt slot math and CalDAV output.
**Do this instead:** Store UTC instants + IANA timezone string; do wall-clock rule math in the engine in host tz; emit VEVENTs with correct TZID or UTC.

## Integration Points

### External Services

| Service | Integration Pattern | Notes |
|---------|--------------------|-------|
| CalDAV server | RFC 6764 discovery (`/.well-known/caldav` → principal → calendar-home → collections), RFC 4791 REPORT/PUT/DELETE | Google and iCloud **reject** `free-busy-query` (400/403/405/501) — must fall back to `calendar-query` + local expansion; iCloud redirects the calendar-home to a `pNN-caldav.icloud.com` host — resolve hrefs against the answering URL; some servers omit ETags on PUT — re-PROPFIND `getetag` |
| SMTP provider | lettre, STARTTLS/SMTPS, connection reuse off (send-per-job) | App passwords, not OAuth (out of scope); test-connection button in dashboard |
| Video links | Pure URL templating (Jitsi room from slug, Meet/Teams pasted or pattern URL) | No API-created meetings — keeps integration surface at zero |

### Internal Boundaries

| Boundary | Communication | Notes |
|----------|---------------|-------|
| HTTP ↔ booking service | Direct fn calls with domain errors | Handlers never touch SQL directly for writes |
| Booking service ↔ CalDAV | `CalendarProvider` trait | Fake impl in tests; real impl does network |
| Availability engine ↔ everything | Pure data in/out | No trait needed — it takes plain values |
| Booking service ↔ email/scheduler | Outbox rows in SQLite | Decouples request time from side-effect time; survives crash |
| Scheduler ↔ HTTP cron endpoint | Shared `run_due_work()` fn | Same idempotent claim logic both ways |

## Sources

- RFC 4791 (CalDAV): free-busy-query REPORT §7.10, ETag/If-Match concurrency, read-free-busy privilege — datatracker.ietf.org/doc/html/rfc4791
- RFC 6764 well-known CalDAV discovery
- Nylas "CalDAV Explained: Protocol and Pitfalls" — discovery sequence (~4 XML round-trips), provider behavior
- omnical/caldav (PHP, production CalDAV client) — concrete quirk table: free-busy fallback matrix (Google/iCloud refuse REPORT), If-None-Match `*` on PUT, ETag re-PROPFIND, href resolution against answering host (iCloud pNN hosts)
- calrs / intellek/calendar-rs (Rust) — closest architectural analog: axum + sqlx SQLite WAL + reqwest/quick-xml/icalendar, `CalendarProvider` trait, `availability_rules` schema, `compute_slots_from_rules()`, troubleshoot view
- OpenCalendar (nchemb/opencalendar) — booking claim under lock with live free/busy re-check, fail-closed calendar errors, durable outbox with SKIP LOCKED + backoff, "calendar write fails after claim → booking stays confirmed + retry job + alert"
- CloudMeet (dennisklappe/CloudMeet) — feature/route reference (`[slug]`, `api/availability`, `dashboard`, shared `slots.ts`); cron reminder Worker every 5 min with `CRON_SECRET` (and its documented footgun: secret optional while reminders on)
- Cal.com architecture (availability as isolated module, single slot-generation path) — general ecosystem knowledge, MEDIUM confidence on specifics

---
*Architecture research for: self-hosted CalDAV meeting scheduler (Bookie)*
*Researched: 2026-11-20*
