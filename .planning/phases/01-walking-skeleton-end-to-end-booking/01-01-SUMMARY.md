---
phase: 01-walking-skeleton-end-to-end-booking
plan: 01
one_liner: "Walking skeleton green: boot → TOML/env config → self-migrating SQLite WAL (full v1 schema) → real booking via claim tx → read-back on slot page; 31 tests"
requirements_completed: [AVAIL-01, AVAIL-03, BOOK-01, BOOK-02, TIME-01]
subsystem: booking-core
tags: [rust, axum, sqlx, sqlite, askama, chrono-tz, icalendar]

requires:
  - phase: 01 (plan 01-01 task 1, commit 4a0627c)
    provides: crate scaffold, config resolve (D-01/D-02), SecretString, CLI, CalendarProvider trait

provides:
  - Store (SQLite WAL + embedded migrations + bind-only SQL layer)
  - Full v1 schema (9 tables) incl. ux_bookings_slot partial unique index
  - Pure availability engine compute_slots + local_to_utc (D-07 policy)
  - booking::service::book claim transaction (BEGIN IMMEDIATE, UNIQUE -> 409)
  - boot_open(cfg) production boot sequence
  - AppState + build_router (slot page, book POST PRG, confirmation, .ics, 404)
  - tests/walking_skeleton.rs regression spine (waves 2-4 must keep green)
affects: [01-02, 01-03, 01-04, phase-2-calendar, phase-3-email]

tech-stack:
  added: [sqlx 0.9.1 (runtime query/query_as + migrate!), askama 0.16 SSR templates, icalendar 0.17, chrono-tz, validator 0.21, rand 0.10]
  patterns:
    - "macro-free sqlx: static query text + .bind() only (TM-P1-03), enforced by grep"
    - "DB unique index as double-booking arbiter inside BEGIN IMMEDIATE tx"
    - "pure engine + injected clock (fn() -> DateTime<Utc>) in AppState"
    - "HtmlTemplate<T> newtype bridging askama 0.16 to axum IntoResponse"

key-files:
  created:
    - migrations/0001_core_schema.sql
    - migrations/0002_bookings.sql
    - migrations/0003_outbox_tokens.sql
    - migrations/0004_calendar.sql
    - src/db/mod.rs
    - src/db/models.rs
    - src/availability/{mod,tz,rules,engine}.rs
    - src/booking/{mod,error,service}.rs
    - src/http/{mod,templates,public}.rs
    - src/video.rs
    - templates/{base,slot,confirmation,error_404}.html
    - tests/walking_skeleton.rs
    - tests/common/mod.rs
  modified: [src/lib.rs (boot_open), src/main.rs (serve wiring), src/config.rs (valid_slug pub(crate)), Cargo.toml (deps + sqlx macros feature)]

key-decisions:
  - "BEGIN IMMEDIATE via Connection::begin_with(\"BEGIN IMMEDIATE\") — sqlx 0.9.1 has no SqliteTransactionMode/TransactionOptions (docs.rs 404, verified 2026-11-22)"
  - "sqlx features must include 'macros' in 0.9 (migrate! lives in a #[cfg(feature=macros)] module); macro-free rule (no query!/query_as!/sqlx.toml) now enforced by the plan's negative greps + review, not feature gating"
  - "ICS emits TZID-qualified wall time only, no VTIMEZONE (icalendar 0.17.17 has no VTIMEZONE support; full VTIMEZONE deferred to Phase 2 CalDAV write path)"
  - "Slot whose wall-clock END falls in a DST gap is excluded too (end time does not exist; D-07 forbids silent shift)"
  - "View structs own their Strings (no lifetime friction in handlers); HtmlTemplate render failure -> 500 with generic UI-SPEC copy, never blank/panic"
  - "Outbox/token/calendar tables created now (v1-complete schema mandate) though consumers land in Phases 2-4"

requirements-completed: [AVAIL-01, AVAIL-03, BOOK-01, BOOK-02, TIME-01]

duration: ~2h (recovered plan; task 1 was 4a0627c)
completed: 2026-11-22
---

# Phase 1 Plan 01: Walking Skeleton Summary

**`bookie serve` boots on a clean dir, self-migrates the full v1 SQLite schema, seeds from config, and serves a slot page where a visitor claims a 30-min slot through a race-safe transaction — second claim gets the UI-SPEC 409 and the read-back shows the slot gone.**

## What was built (task 2)

- **migrations/0001–0004** — all 9 v1 tables. `bookings` stores `local_start`/`local_end` (naive wall-clock TEXT) + `zone_id` as source of truth with `utc_start`/`utc_end` derived (TIME-01/D-07). `ux_bookings_slot` = UNIQUE `(event_type_id, local_start) WHERE status IN ('pending','confirmed')` — the TM-P1-01 arbiter.
- **src/db** — `Store::connect` (creates parent dir, WAL + busy_timeout + foreign_keys, embedded `sqlx::migrate!`), `connect_memory()` (max_connections(1)), row readers + idempotent seeders, all SQL bind-only static text (TM-P1-03). `Store` is `Clone` (pool handle) — forced by the RED suite.
- **src/availability** — `local_to_utc` (gap -> None, ambiguous -> first/earlier offset, D-07) and pure `compute_slots` (weekly windows + overrides -> grid walk -> drop gap/past/busy).
- **src/booking** — `book()` claim tx: checkout conn -> `begin_with("BEGIN IMMEDIATE")` -> re-validate slot via same engine -> overlap re-check -> INSERT -> commit; UNIQUE violation maps to `BookingError::SlotTaken` -> 409.
- **src/video.rs** — D-09: jitsi `https://{host default meet.jit.si}/bookie-{slug}-{n}`, custom `{code}`/`{slug}` template, none -> None.
- **src/ics.rs** — TZID-qualified DTSTART/DTEND, never `Z` (unit test asserts).
- **src/http** — `AppState { store, cfg, calendar: Arc<dyn CalendarProvider>, clock }`, `build_router` (GET slot page, POST book PRG 303 -> confirmation, GET confirmation, GET calendar.ics, 404 fallback). Slug validated `^[a-z0-9-]{1,64}$` before any DB lookup (TM-P1-04). UI-SPEC copy verbatim (`SLOT_TAKEN_COPY` etc.). askama templates with system-font CSS (D-06).
- **src/lib.rs** — `boot_open(cfg) -> Result<(Store, RuntimeConfig), BootError>`: connect + seed; `main.rs serve()` wires it + graceful shutdown (Task 1 behavior intact).

## Tests (GREEN)

`cargo test` totals: **31 passed, 0 failed, 0 ignored** (lib 26 + bin 0 + integration 5 + doc 0).

- Walking skeleton: `migrations_create_all_tables`, `wal_on_live_db`, `end_to_end_booking`, `double_book_returns_409`, `unknown_event_returns_404`
- Unit: engine `weekday_grid_bounds` (31 slots 09:00–16:30, first utc 08:00), `busy_intervals_drop_overlapping_slots`, `gap_slots_are_excluded`; tz gap/ambiguous/normal; ics TZID-no-Z; video 3 modes; db unique-violation detection; config/secrets (task 1) retained.

### RED/GREEN evidence

- RED (captured before task 2, at 4a0627c + untracked tests/): `cargo test` failed to compile — `unresolved import bookie::db / bookie::http / boot_open` (suite authored against modules that did not exist).
- GREEN: all 5 walking-skeleton tests + 26 unit tests pass; `cargo clippy --all-targets -- -D warnings` exit 0; `cargo fmt` clean.
- Manual CLI proof (temp dir): `cargo run -- serve --config config.example.toml` created `bookie.db` + `-wal`/`-shm`; python3 `PRAGMA journal_mode` -> `wal`; all 9 tables + `_sqlx_migrations` present; `curl /h/host/30min` contains "30 Minute Meeting"; `/h/host/nope` -> 404.
- Negative greps (exit 1 = pass): `grep -rn "query_as!\|query!\|sqlx.toml" src/` -> empty; `grep -rn "format!(.*SELECT\|format!(.*INSERT" src/` -> empty. `grep -n ux_bookings_slot migrations/0002_bookings.sql` -> line 34.

## Deviations from plan/skeleton

1. **sqlx `macros` feature enabled** (skeleton pinned features without it). In sqlx 0.9.1 the `migrate!` macro_rules sits in a `#[cfg(feature = "macros")]` module (sqlx-0.9.1/src/lib.rs:98) and FromRow derive ships in the same crate — the 0.8-era "omit macros compile-enforces macro-free" note no longer holds. Macro-free rule is now enforced by the plan's negative greps (both pass) + review. Recorded in Cargo.toml comment.
2. **BEGIN IMMEDIATE surface**: plan's primary `begin_with_options(TransactionOptions { sqlite_transaction_mode: Immediate })` does not exist in 0.9.1 (docs.rs 404 for both symbols); used the documented fallback `Connection::begin_with("BEGIN IMMEDIATE")` — rationale comment in `src/booking/service.rs`.
3. **DST-gap END rule**: engine also excludes slots whose wall-clock END lands in the gap (e.g. 01:30–02:00 on Paris spring-forward day) since the end time does not exist; test documents it.
4. chrono 0.4.45 moved `num_days_from_monday` to `Weekday` (`day.weekday().num_days_from_monday()`).

## Lessons

- Verify third-party API surfaces against the vendored registry source (`~/.cargo/registry/src/.../<crate>-<version>`) when docs.rs 404s — the manifest's feature gates (e.g. sqlx `macros` gating `migrate!`) are ground truth.
- A RED suite authored pre-implementation encodes API requirements (e.g. `Store: Clone`) — treat its compile errors as spec, not noise.
- Never feed `read_file` output (line-number prefixed) back into a file write; strip prefixes or use raw file reads for scripted edits.

## notes_for_next_executor (01-02 seams)

- `bookie::boot_open(RuntimeConfig) -> Result<(Store, RuntimeConfig), BootError>` — extend seeding here, not in main.
- `Store` (Clone): `connect(&Path)`, `connect_memory()`, `pool()`. All SQL through `src/db/models.rs` readers/seeders — keep bind-only.
- `availability::engine::compute_slots(&SlotSpec, rules, overrides, busy: &[Interval], day, &Tz, now)` -> `Vec<OpenSlot>`; `tz::local_to_utc(NaiveDateTime, &Tz) -> Option<DateTime<Utc>>`.
- `booking::service::book(...)` is the ONLY writer of bookings; map new failure modes through `BookingError` -> status in `http/public.rs`.
- `AppState { store: Arc<Store>, cfg: Arc<RuntimeConfig>, calendar: Arc<dyn CalendarProvider>, clock: fn() -> DateTime<Utc> }` — 01-04 wraps the same public router group with the limiter; keep `build_router` signature stable.
- Test harness: `tests/common/mod.rs` — `memory_store_seeded()`, `router_for(store, cfg)`, `get/post_form`, `fixed_now()` = 2026-12-07 08:00 UTC.
