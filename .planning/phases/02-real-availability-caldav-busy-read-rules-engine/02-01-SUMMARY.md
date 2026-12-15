---
phase: 02-real-availability-caldav-busy-read-rules-engine
plan: 01
one_liner: "SEC-02 + SEC-04 closed: hand-rolled SSRF CIDR blocklist (const Cidr tables, v4-mapped unwrap, per-connection allow_private) enforced at boot in config::resolve; migration 0005 (busy_cache unique index + allow_private/free_busy_supported/backoff_until/consecutive_failures); Store::connect locks the DB file to 0600 (WAL siblings best-effort); config [[caldav]] seeded into calendar_connections at boot (D-11, idempotent upsert, opaque password_bytes); 100 tests (baseline 80 + 20)"
requirements_completed: [SEC-02, SEC-04]
subsystem: calendar-connection-security
tags: [rust, security, ssrf, caldav, sqlite, permissions, migrations, seeding, tdd]

requires:
  - phase: 01 (plan 01-04)
    provides: boot_open boot sequence, seed_event_types/seed_availability/seed_date_overrides idiom, Store::connect/connect_memory, is_unique_violation, SecretString, FileConfig/resolve two-stage config, tests/common harness

provides:
  - "bookie::calendar::ssrf — ip_is_blocked(IpAddr) -> bool, resolve_and_check(host, allow_private) -> Result<Vec<IpAddr>, SsrfBlock>, url_host(url) -> Option<&str>, SsrfBlock::{Blocked{host,offenders},Unresolvable{host}}"
  - "CaldavSection.allow_private: bool (serde default false) + CaldavSection.exclude_calendars: Vec<String> (default empty)"
  - "migrations/0005_caldav_phase2.sql — idx_busy_cache_calendar_range UNIQUE(calendar_id, range_start, range_end); calendar_connections += allow_private, free_busy_supported, backoff_until, consecutive_failures"
  - "models::seed_caldav_connections(pool, &[CaldavSection]) -> Result<()> — idempotent upsert on (base_url, username), enabled=1 on insert"
  - "models::excluded_by_list(cal_url, display_name, excludes) -> bool — case-insensitive name equality OR URL substring (D-12, consumed by 02-02)"
  - "Store::connect sets 0600 on the DB file (boot error on failure) and best-effort 0600 on -wal/-shm siblings (warn)"
---

# 02-01 SUMMARY — Secure connection foundations (wave 1)

## What was built

**Task 1 — SSRF guard (SEC-02, TM-P2-01).** New `src/calendar/ssrf.rs`: a
default-deny blocklist as const tables of the existing `config::Cidr` type
(15 IPv4 + 6 IPv6 ranges per research §5.1 — zero new dependencies; the
`ipaddr` crate is dead, research C3). v4-mapped IPv6 (`::ffff:a.b.c.d`) is
unwrapped via `to_ipv4_mapped()` BEFORE classification, because std
`is_loopback()`/`is_private()` return false for mapped addresses (research
C4 — the test asserts the std trap explicitly). `resolve_and_check` resolves
through `ToSocketAddrs` (IP literals need no DNS), rejects when any resolved
IP matches a blocklist range unless `allow_private` opts out, and reports
each offender with the catching CIDR. `url_host` extracts the host from
http(s) URLs, stripping userinfo/port/brackets, rejecting other schemes.
`CaldavSection` gained `allow_private: bool` (serde default false) and
`exclude_calendars: Vec<String>` (default empty, D-12 semantics documented;
matching helper lives in models for 02-02). `config::resolve` now validates
every `[[caldav]]` entry: non-http(s) URL → fail-fast `ConfigError::Invalid`;
blocked resolved range → boot error naming the entry and range
(`"caldav[0].url resolves to blocked range 127.0.0.0/8 — set allow_private =
true only for trusted LAN calendars"`); unresolvable host → warn and
continue. `config.example.toml` documents both new keys with the security
warning.

**Task 2 — schema, perms, seeding (SEC-04, TM-P2-03/04, D-11).**
`migrations/0005_caldav_phase2.sql`: unique index
`idx_busy_cache_calendar_range ON busy_cache(calendar_id, range_start,
range_end)` (conflict target for the 02-02 `ON CONFLICT DO UPDATE` upsert)
plus four `calendar_connections` columns — `allow_private INTEGER NOT NULL
DEFAULT 0`, `free_busy_supported INTEGER` (NULL=unprobed/1/0, 02-04),
`backoff_until TEXT` (RFC3339 UTC, 02-04 PD-14), `consecutive_failures
INTEGER NOT NULL DEFAULT 0` (02-01 owns, 02-04 PD-14 consumes) — each with a
header comment naming its consumer plan. `Store::connect` calls a new
`secure_db_files` after migrations: `set_permissions(0600)` on the DB file is
a boot error on failure (a fresh world-readable credential store must never
run); `-wal`/`-shm` siblings are best-effort (NotFound skipped silently,
other errors warn — TM-P2-04 residual risk: mid-run recreation falls back to
umask perms until the next connect). `connect_memory` unchanged.
`models::seed_caldav_connections` upserts each `[[caldav]]` entry keyed on
`(base_url, username)`: UPDATE refreshes `password_bytes` + `allow_private`
in place (row ids stable), INSERT creates with `enabled = 1`. The password
rides as an OPAQUE BLOB written only through the named `SecretString::expose()`
path (SEC-04; unencrypted interim posture per D-11/PD-4 — real
encrypted-at-rest is V2-07). `models::excluded_by_list` is the pure D-12
matcher (case-insensitive display_name equality OR URL substring).
`boot_open` seeds caldav connections after `seed_date_overrides`, warn-and-
continue like the other seeders.

## Tests (TDD: RED captured before implementation, per task)

**RED evidence, Task 1** (`cargo test --test ssrf` against unimplemented
module — legitimate compile-failure RED per the prompt): 7 errors —
`E0432 unresolved import bookie::calendar::ssrf`, `E0560 ×4` (`CaldavSection`
has no field `allow_private` / `exclude_calendars`), `E0609 ×2` (same fields
not readable).

**GREEN evidence, Task 1:** `tests/ssrf.rs` 10/10 passed —
`blocks_rfc1918_and_loopback`, `blocks_linklocal_metadata_and_cgnat`,
`blocks_v4_mapped_loopback_and_private`, `blocks_ula_linklocal_multicast_v6`,
`allow_private_bypasses_blocklist`, `public_ip_allowed`,
`resolve_and_check_rejects_blocked_host`,
`resolve_rejects_blocked_caldav_url`,
`resolve_allows_private_for_lan_calendar`,
`url_host_extracts_host_and_rejects_non_http` (+2 lib unit tests inside
`ssrf.rs`: `v4_mapped_unwrap_precedes_classification`,
`url_host_strips_userinfo_and_port`). Acceptance greps: `grep -rn "ipaddr"
Cargo.toml` → empty; `grep -n "is_loopback()" src/calendar/ssrf.rs` → shows
the documented std trap + the `to_ipv4_mapped` unwrap before classification.

**RED evidence, Task 2** (`cargo test --test caldav_seeding`): 11 errors —
`E0425 ×10` (`seed_caldav_connections` / `excluded_by_list` not found in
`models`) + 1 `E0716` (a temporary-value bug in my own test, fixed before
implementing; recorded for honesty).

**GREEN evidence, Task 2:** `tests/caldav_seeding.rs` 8/8 passed —
`seed_upserts_idempotent`, `password_bytes_roundtrip_is_opaque`,
`db_file_mode_is_0600`, `wal_siblings_get_0600_best_effort`,
`busy_cache_unique_index_enforced`, `excluded_calendar_check_busy_zero`,
`debug_output_never_contains_password`, `migration_version_count_is_five`.
Acceptance greps: `set_permissions` in `src/db/mod.rs` (×2: main file +
siblings); `expose()` outside `src/secrets.rs` → only `src/db/models.rs`
seeding sites; `consecutive_failures` ADD COLUMN present in 0005;
`migrations_create_all_tables` still passes; version count = 5.

**Baseline delta:** 80 passed (2026-12-14 HEAD) → **100 passed / 0 failed /
0 ignored** (full `cargo test`, 2026-12-15): lib 44→46, ssrf 0→10,
caldav_seeding 0→8, walking_skeleton 11 (unchanged), time_model 10,
ui_contract 10, rate_limit 5. Gate: `cargo fmt` clean, `cargo clippy
--all-targets -- -D warnings` clean (5 findings fixed: 3×
`field_assignment_outside_initializer` → struct-update syntax, 2×
`cloned_ref_to_slice_refs` → `slice::from_ref`), full suite green.

## Deviations

- **Unresolvable caldav host = boot WARNING, not boot abort** (disproof-rule
  record): the plan's Task 1 action says validation includes "host resolves"
  as fail-fast, but Phase 1's own test `full_d01_sections_parse_when_absent_and_present`
  (`src/config.rs:829–895`) configures `url = "https://caldav.example.com/dav/"`
  and asserts `resolve()` succeeds — and that hostname does not resolve in
  this environment (`getent hosts caldav.example.com` → rc=2, verified
  2026-12-15). Hard-failing on DNS would break a green Phase 1 test and
  violate the plan's own green-state note ("All 80 Phase 1 tests stay green").
  Resolution: `SsrfBlock::Unresolvable` is a distinct variant; boot warns and
  continues; the security boundary is the request-time resolve-then-pin check
  in 02-02 (D-13 fail-closed). All *blocked-range* criteria are fully
  enforced at boot as specified. The plan's acceptance tests (which use the
  IP literal `127.0.0.1`, needing no DNS) pass exactly as written.
- **One extra test beyond the plan's named list:** `migration_version_count_is_five`
  (in `tests/caldav_seeding.rs`) — the plan's Task 2 acceptance requires
  "migration version count is 5"; encoding it as a test makes that a
  regression guard rather than a manual check. No out-of-plan files touched.
- **clippy-driven test refactors** (struct-update syntax, `slice::from_ref`)
  are cosmetic and confined to my two new test files.

## Decisions

- **Blocklist = const `Cidr` tables reusing `config::Cidr`** (PD-1): zero new
  deps, one CIDR implementation in the codebase, `contains` already tested by
  Phase 1's trusted-proxy path. First matching range is reported so the boot
  error names the offender precisely.
- **`url_host` is hand-rolled string parsing, not the `url` crate**: the
  config layer has no URL parser dependency and the authority-extraction rules
  needed here are ~25 lines; non-conforming inputs (no scheme, empty host,
  non-http) fail fast at resolve.
- **Main-file chmod failure is a boot error; sibling failures warn** (PD-3 /
  plan text): the DB file holds opaque credential bytes, so a fresh
  world-readable DB must never run; `-wal`/`-shm` may not exist yet at connect
  time and SQLite may recreate them mid-run with umask perms — that residual
  risk (TM-P2-04) is documented and re-asserted at every connect.
- **Seeder = SELECT-then-UPDATE/INSERT on `(base_url, username)`**, mirroring
  the Phase 1 `seed_event_types` idiom (keeps row ids stable; `enabled` stays
  runtime-managed, only set to 1 on INSERT). `password_bytes` is written only
  from `SecretString::expose()` — the grep-verified single sanctioned call
  site (the other sanctioned use, Basic-auth header construction, lands in
  02-02).
- **`excluded_by_list` is a pure function in models**, not wired into any
  query yet: D-12 matching is consumed by 02-02 discovery; shipping it pure
  makes it unit-testable now (done) without inventing schema it doesn't own.

## Lessons

- **Environment DNS is part of the design surface.** A "host must resolve"
  boot check silently collides with fixture hostnames that only resolve on
  machines with upstream DNS. When a plan criterion meets a locked green test,
  encode the escape hatch as an explicit error variant (`Unresolvable`) with a
  named owner for fail-closed behavior (02-02), not as a silent reinterpretation.
- **The lint tool in this environment parses without `--edition 2024`** and
  floods `async fn` E0670 false positives on every edit; cargo itself is the
  source of truth — verify with real `cargo test`/`cargo clippy` runs, not the
  inline lint echo.
- **`cargo fmt` after writing, before committing**, keeps gate commits clean:
  the gate's fmt pass reformatted 4 files here; committing fmt output as its
  own `style(02-01)` commit kept the two `feat` commits semantically pure.
- **Const tables of a borrowed struct type work fine** (`const BLOCKED_V4:
  &[Cidr]`) — no need for a parallel CIDR representation just because the
  original type lives in another module.
- **v4-mapped unwrap must precede ANY classification** — putting it inside a
  private `matching_block` helper (rather than at each call site) makes the
  C4 trap structurally impossible to bypass later.