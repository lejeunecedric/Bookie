# Phase 1 Skeleton — Walking Skeleton (End-to-End Booking)

**Created:** 2026-11-20 (gsd-planner)
**Mode:** mvp — vertical slices, walking skeleton first
**Phase dir:** `.planning/phases/01-walking-skeleton-end-to-end-booking/`

## The Skeleton Slice

One end-to-end path, built first and deepened by every later plan:

```
bookie serve --config config.toml
  → config load (TOML + BOOKIE__SECTION__KEY env, D-01/D-02)
  → SQLite open (WAL, busy_timeout, foreign_keys) + embedded self-migration
    (FULL v1 schema: event_types, availability_rules, date_overrides,
     bookings + partial unique index, email_outbox, booking_tokens,
     calendar_connections, calendars, busy_cache)
  → seed event_types / availability_rules / date_overrides from config
  → GET  /h/{host_slug}/{event_slug}          (slot page, SSR askama)
  → POST /h/{host_slug}/{event_slug}/book     (claim tx → booking row)
  → GET  /h/{host_slug}/{event_slug}/book/{id} (confirmation + .ics)
  → read-back: booked slot gone from the slot page
```

Every plan below is a **complete vertical slice** (UI + API + DB touched together). No plan is a horizontal layer.

## Plan / Wave Structure

| Plan | Wave | depends_on | Objective (one line) |
|------|------|------------|----------------------|
| 01-01 | 1 | — | Boot the binary: config + CLI + full-schema self-migrating SQLite + a minimal end-to-end booking the slot page can show and re-read. |
| 01-02 | 2 | 01-01 | Make the time model honest: DST-safe pure availability engine (weekly hours + overrides + injected clock) surfaced on the page in the visitor's timezone. |
| 01-03 | 3 | 01-02 | Deliver the approved UI-SPEC contract: day strip + htmx day switching, tz auto-detect/override selector, full booking form, confirmation page with .ics and video links. |
| 01-04 | 4 | 01-03 | Close the security gate: per-IP rate limiter with 429 + Retry-After, plus the phase-level acceptance suite (concurrency, rate-limit bypass, full boot→book→read-back). |

Waves are strictly sequential: each wave deepens the same slice and each depends on the prior plan's routes/templates/schema being present. **Green-state invariant:** after every plan `cargo build`, `cargo clippy -- -D warnings` and `cargo test` pass; the walking-skeleton acceptance test from 01-01 stays green in every later wave (later plans may extend it, never break it).

## Requirement Coverage (all 8 must appear in plan frontmatter)

| REQ-ID | Primary plan(s) |
|--------|-----------------|
| AVAIL-01 | 01-01 (schema + config seed), 01-02 (per-event-type slot generation), 01-03 (video per event type) |
| AVAIL-03 | 01-01 (seed), 01-02 (weekly-hours engine) |
| BOOK-01 | 01-01 (page), 01-02 (visitor-tz display), 01-03 (override UI) |
| BOOK-02 | 01-01 (name/email/notes), 01-03 (attendees + validation) |
| SEC-03 | 01-04 |
| TIME-01 | 01-01 (schema local_start + zone_id), 01-02 (UTC derived) |
| TIME-02 | 01-02 (DST policy + test suite) |
| TIME-03 | 01-02 (host-zone compute / visitor-zone display), 01-03 |

Decision coverage: D-01, D-02 → 01-01 · D-07, D-08 → 01-02 · D-03, D-04, D-05, D-06, D-09 → 01-03 · rate-limiter discretion → 01-04.

## Planner Decisions (Claude's Discretion — DECIDED here, not left open)

### Crate / module layout
Single crate `bookie` with lib + bin split (MoriNet shape, simpler than a workspace at this size; SaussuNet's "lib has zero HTTP deps" rule is kept as a **module convention**: `availability/`, `booking/`, `db/`, `calendar/` never import axum).
```
Cargo.toml                      # [lib] name = "bookie" + [[bin]]
src/lib.rs                      # boot_open(cfg) -> (Store, RuntimeConfig) — serve + tests share it
src/main.rs                     # clap CLI: serve / hash-password / --version; wiring only
src/config.rs                   # D-01/D-02 two-stage FileConfig → RuntimeConfig
src/secrets.rs                  # SecretString newtype (Debug renders ***)
src/db/mod.rs                   # pool (WAL, busy_timeout 5s, foreign_keys) + sqlx::migrate!
src/db/models.rs                # row structs + runtime query/query_as (bind-only)
src/http/mod.rs                 # AppState { store, cfg, clock, calendar, rate } + router assembly
src/http/public.rs              # slot page, book POST, confirmation, .ics
src/http/middleware.rs          # per-IP rate limiter (SEC-03)
src/http/templates.rs           # askama render helpers + HtmlTemplate IntoResponse wrapper
src/availability/engine.rs      # pure compute_slots (injected clock + busy intervals)
src/availability/rules.rs       # weekly hours / overrides / rule vocab
src/availability/tz.rs          # D-07 DST policy (gap exclude, ambiguous first)
src/booking/service.rs          # claim transaction (only writer of bookings)
src/booking/error.rs            # BookingError → HTTP mapping (IntoResponse in http layer)
src/calendar/mod.rs             # CalendarProvider trait + NoopProvider (calendar-blind stub)
src/ics.rs                      # on-the-fly .ics (icalendar, TZID + VTIMEZONE, never Z)
src/video.rs                    # D-09 jitsi/custom URL templating (pure)
templates/                      # askama: base, slot, slots_panel, booking_panel, confirmation, error_404, rate_limited
static/css/app.css              # single embedded stylesheet (rust-embed)
static/js/htmx.min.js           # vendored htmx 4.0.2
migrations/                     # see numbering below
tests/common/mod.rs             # memory-store + router test helpers
tests/walking_skeleton.rs       # acceptance suite
tests/rate_limit.rs             # SEC-03 suite
```

### sqlx 0.9 pins (verified against the published 0.9.1 crate manifest, 2026-11-20; amended 2026-11-22 by 01-01 execution)
- `sqlx = { version = "0.9.1", default-features = false, features = ["sqlite", "runtime-tokio", "chrono", "migrate", "macros"] }`.
  **STACK.md's `runtime-tokio-rustls` does not exist in 0.9.1** — TLS features are separate (`tls-rustls*`) and irrelevant to SQLite. **Amendment (01-01):** `macros` must stay ON — in 0.9.1 `sqlx::migrate!` lives behind it (and `FromRow` derive ships in the same crate). The macro-free rule (no `query!`/`query_as!`) is therefore enforced by the plans' negative-grep acceptance, not by feature omission.
- **Macro-free:** runtime `sqlx::query` / `query_as` only; no `query!`/`query_as!`, no `sqlx.toml`, no `cargo sqlx prepare`. Never interpolate user data into SQL text (bind-only; static literals only in query strings — sqlx 0.9 SqlSafeStr rule satisfied by construction).
- **BEGIN IMMEDIATE (verified at execution, 01-01):** `SqliteTransactionMode`/`begin_with_options` do NOT exist in sqlx 0.9.1 (docs.rs 404). The used surface is `Connection::begin_with("BEGIN IMMEDIATE")` on a checked-out connection (see `src/booking/service.rs` rationale comment).
- Migrations: `sqlx::migrate!("./migrations")` (single crate → root-relative path); test asserts every v1 table exists so a wrong path can never silently embed nothing.
- Test pools: `sqlite::memory:` pinned to `max_connections(1)` regardless of 0.9 shared-cache behavior (version-proof).

### Migration numbering style
`NNNN_snake_case.sql`, zero-padded 4-digit (both analogs' style):
`0001_core_schema.sql` (event_types, availability_rules, date_overrides) · `0002_bookings.sql` (bookings + `ux_bookings_slot` partial unique index) · `0003_outbox_tokens.sql` (email_outbox, booking_tokens) · `0004_calendar.sql` (calendar_connections, calendars, busy_cache). Tables for Phases 3–5 exist from day one with header comments explaining the future consumer.

### Rate limiter (SEC-03) — parameters + tower placement
Hand-rolled fixed-window (tower-http has no rate-limit layer; MoriNet's `api_rate_check` is the sanctioned pattern). Parameters: **30 requests / 60 s per IP**, applied to the whole public route group. Key = lowercase **sha256 hex of the socket IP** (raw IP never used as a map key or logged). Socket IP is authoritative; `X-Forwarded-For` is consulted **only** when `[server] trusted_proxy` (CIDR) is configured and the socket peer matches it. Placement: `axum::middleware::from_fn_with_state` layer merged onto the public `Router` before `.with_state`, check before handler, std Mutex map in AppState never held across await, 429 + `Retry-After` + HTML rate-limited page (UI-SPEC Page 4).

### askama 0.16 axum integration — VERIFIED, no feature exists
askama 0.16.1's published feature list (crates.io, 2026-11-20) is `config, derive, std, urlencode, serde_json, full, …` — **there is no axum/IntoResponse feature**. Decision: use askama default features and implement a thin `HtmlTemplate<T: Template>` newtype in `src/http/templates.rs` implementing `axum::response::IntoResponse` (render → `Html`). Do not hunt for a feature flag.

### Other dependency decisions
- **sha2 + hex: ADD now** (rate-limiter key hashing; matches MoriNet hashed-key idiom and pre-stages Phase 3 token hashing).
- **tower dev-dependency: ADD** `tower = { version = "0.5", features = ["util"] }` for `ServiceExt::oneshot` router tests (stable alternative to the RC `axum-test`).
- **webpki-roots: DEFER to Phase 2** — Phase 1 makes zero outbound TLS connections; recorded explicitly per PATTERNS flag #4.
- **tokio features: minimal** `["macros", "rt-multi-thread", "sync", "time", "net"]` — not `full` (PROJECT.md dep-tree constraint; sync for the rate map, time for the scheduler stub interval).
- **CalendarProvider: `async-trait` 0.1** — the trait must be `dyn`-injectable (fake in tests, NoopProvider in prod); native async-fn-in-trait is not dyn-compatible. Matches MoriNet's `EmailSender` precedent.
- **chrono project-wide, `time` crate banned** (also forced by icalendar's chrono-tz feature).
- **rand 0.10** for video `{code}` generation (breaking API vs 0.8 tutorials).

### CSS micro-architecture (per UI-SPEC, decided)
One embedded stylesheet `static/css/app.css`, section order: `:root` tokens → reset (~15 lines) → layout primitives (`.container`, `.card`, `.stack-*`) → components (`.day-strip`, `.slot`, `.field`, `.btn`) → states (`.is-loading`, `:disabled`) → `@media (prefers-color-scheme: dark)` token overrides. Target < 12 KB. Server emits a small inline `:root` block with `--accent`, `--accent-contrast` (contrast-vs-white/black winner) and `--accent-soft` (12% alpha) computed in Rust from `[server] accent_color` (D-06).

### Test harness layout
Unit tests inline `#[cfg(test)]` (config env tests behind a static `ENV_LOCK` Mutex; DST suite in `availability/tz.rs`; rate-limiter unit tests inject `now`). Integration: `tests/common/mod.rs` (memory Store helper, one-connection pin; router builder via `tower::ServiceExt::oneshot`), `tests/walking_skeleton.rs` (boot→migrate→book→read-back + WAL assertion + all-tables assertion + concurrency), `tests/rate_limit.rs` (burst → 429 + Retry-After + XFF-spoof ignored).

**Executor note on negative grep assertions:** several acceptance criteria assert a grep "returns nothing" / count is 0 — `grep` exits 1 on zero matches, so **exit 1 with empty output IS the pass condition** for those lines; never treat it as a failed gate.

**Engine signature deviation (intentional):** `compute_slots(event_type, rules, overrides, busy, day, host_zone, now)` takes a single `day` + zone rather than ARCHITECTURE Pattern 1's sketch `window` tuple — the day-strip design (one day per request) makes per-day the natural purity boundary. Later phases follow the implemented signature, not the research sketch.

## Threat Model (phase-level, ASVS L1, block-on-high)

Every PLAN.md repeats this block with its per-plan mitigations.

| ID | Threat | Arbiter mitigation |
|----|--------|--------------------|
| TM-P1-01 | Double-booking race (check-then-act between availability and insert) | Partial unique index `ux_bookings_slot ON bookings(event_type_id, local_start) WHERE status IN ('pending','confirmed')` inside an immediate-mode claim transaction; UNIQUE violation → 409 SlotTaken; proven by concurrent test (01-01 schema, 01-04 test) |
| TM-P1-02 | Rate-limit bypass (spoofed X-Forwarded-For) | Socket IP is the default key; XFF trusted only behind configured `trusted_proxy` CIDR; 429 + Retry-After before the booking path (01-04) |
| TM-P1-03 | SQL injection | Bind-only convention (`.bind()` params, static query text only), macro-free sqlx 0.9 SqlSafeStr surface; no `format!` into SQL ever (all plans) |
| TM-P1-04 | Path traversal on static/embedded assets | Assets served only from the compile-time rust-embed set keyed by fixed route paths (`/static/css/app.css`, `/static/js/htmx.min.js`); no filesystem path joins from request input; slug params validated against `^[a-z0-9-]{1,64}$` before any DB lookup (01-01, 01-03) |
| TM-P1-05 | Secrets in config (admin password, SMTP/CalDAV creds) | Only the argon2id **hash** is ever stored in config (`bookie hash-password` produces it); `SecretString` newtype redacts Debug; inert `[smtp]`/`[[caldav]]` fields redacted too; logging carries method/path/status only, never bodies or PII (01-01) |

## Green-State Notes (why each intermediate wave is green)

- **After 01-01:** the app boots and books end-to-end with a deliberately plain page; every later plan only replaces/augments surfaces, never removes the acceptance path.
- **After 01-02:** the engine replaces the naive day generator in place (same `compute_slots` call site); DST tests are additive.
- **After 01-03:** UI-SPEC replaces the plain templates; routes are additive (confirmation/.ics existed minimally in 01-01); no schema change needed (video_url/attendees_json columns exist from 0002).
- **After 01-04:** middleware is a layer on the existing public router; limiter disabled-able via config for tests that need raw throughput (default on).
