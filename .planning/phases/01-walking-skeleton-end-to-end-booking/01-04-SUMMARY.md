---
phase: 01-walking-skeleton-end-to-end-booking
plan: 04
one_liner: "SEC-03 closed: per-IP fixed-window limiter (sha256-hex key, trusted-proxy XFF rule, 30/60s config-driven) as the outermost layer + UI-SPEC Page 4 429 page + consolidated phase acceptance (real-binary boot→book→read-back→SIGTERM, concurrent-claim arbiter); 80 tests"
requirements_completed: [SEC-03]
subsystem: booking-core
tags: [rust, axum, security, rate-limiting, xff, sha256, acceptance-testing]

requires:
  - phase: 01 (plan 01-01)
    provides: boot_open, graceful SIGTERM shutdown, test harness (router_for, post_form), build_router seam
  - phase: 01 (plan 01-02)
    provides: visitor-tz tests (ROADMAP criterion 2/4 spine), DST suite
  - phase: 01 (plan 01-03)
    provides: single public Router containing every public route (one wrap point), get_with_headers/get_with_cookie helpers

provides:
  - http::middleware::{RateState, rate_check, hash_ip, client_ip, rate_limit} — MoriNet api_rate_check port with injected now + retain prune
  - config: [server] rate_limit_rpm (30) / rate_limit_window_secs (60) / trusted_proxy (CIDR, validated at resolve) + config::Cidr (hand-rolled, no new dep)
  - templates/rate_limited.html — UI-SPEC Page 4 ("Slow down a little" + meta refresh = Retry-After)
  - axum::serve now installs ConnectInfo<SocketAddr> (per-client socket identity in production)
  - tests/rate_limit.rs (5 tests) + walking_skeleton full_boot_acceptance + concurrent_claim_exactly_one_winner
affects: [phase-3-race-proof, phase-6-dashboard, phase-7-packaging]

tech-stack:
  added: []
  patterns:
    - "std Mutex<HashMap<String,(u32,u64)>> fixed window, lock acquired+released inside a sync fn — structurally impossible to hold across await"
    - "XFF honored ONLY when trusted_proxy CIDR configured AND socket peer inside it (leftmost entry wins); socket IP is the untrusted default"
    - "key = hex::encode(Sha256::digest(ip_str)) — raw IP never in map keys, never logged (log line: method/path/status/hex-key)"
    - "real-binary acceptance: CARGO_BIN_EXE_bookie spawn + ephemeral-port probe + std::net::TcpStream HTTP/1.1 (Connection: close) + kill -TERM → exit 0"

key-files:
  created:
    - src/http/middleware.rs (limiter + 7 inline unit tests)
    - templates/rate_limited.html
    - tests/rate_limit.rs (5 tests)
  modified:
    - src/config.rs (rate_limit_rpm/window_secs + Cidr + resolve validation + 1 config test)
    - src/http/mod.rs (AppState.rate field; limiter = outermost .layer on the whole public Router)
    - src/main.rs (rate state wiring; into_make_service_with_connect_info::<SocketAddr>)
    - tests/common/mod.rs (permissive test limits + RateState in router_for)
    - tests/walking_skeleton.rs (full_boot_acceptance, concurrent_claim_exactly_one_winner, rate field)

key-decisions:
  - "TDD: tests/rate_limit.rs + acceptance tests committed RED (e85f396, compile-fail: no field rate_limit_rpm) before implementation (107ac31 GREEN)"
  - "Limiter wraps the ENTIRE public Router including /static/* (plan allowed static outside; chose one-wrap-no-escape for TM-P1-02 — documented in build_router comment; 30/60s never binds real visitors for two cached assets)"
  - "std::net::IpNet is NOT stable (plan anticipated: 'manual mask — no new dependency') → hand-rolled config::Cidr with prefix-mask contains(), validated at resolve naming server.trusted_proxy"
  - "axum 0.8 ConnectInfo: only SocketAddr implements Connected for TcpListener (IpAddr does not) → ConnectInfo<SocketAddr> everywhere, client_ip takes .0.ip()"
  - "main.rs switched to into_make_service_with_connect_info::<SocketAddr>() — without it every production client would share one fallback bucket (found while wiring, not in plan text)"
  - "test-config approach: test_file_config() sets rate_limit_rpm=100_000 (permissive) so the spine never trips; tests/rate_limit.rs lowers per test (5/60, 1/60, 2/60) — router_for signature UNCHANGED"
  - "full_boot_acceptance books on the first weekday strictly after today (host zone) so the day is always in-window and fully open regardless of wall-clock run time; slot value extracted from the served HTML"
  - "concurrent_claim_exactly_one_winner relies on connect_memory's 1-connection pool: the loser's BEGIN IMMEDIATE queues behind the winner and hits ux_bookings_slot → deterministic 303+409, count=1"

tech-notes:
  red-evidence: "cargo test --test rate_limit → error[E0609]: no field `rate_limit_rpm` on type `ServerSection` (compile-fail RED, commit e85f396)"
  green-evidence: "cargo test: 44 lib + 5 rate_limit + 10 time_model + 10 ui_contract + 11 walking_skeleton = 80 passed / 0 failed / 0 ignored (baseline 65, +15); clippy --all-targets -D warnings exit 0; cargo fmt --check clean"

requirements-verification:
  SEC-03:
    - burst_of_six_gets_gets_429_with_retry_after (5 pass, 6th 429 + Retry-After>=1 + Page 4 copy + meta refresh)
    - post_book_path_is_limited_before_handler (booking path limited BEFORE handler — count(*) stays 1)
    - xff_spoof_without_trusted_proxy_still_trips (10 spoofed XFF, trips on 6th)
    - trusted_proxy_xff_rotation_mints_fresh_buckets (documented trusted-topology behavior)
    - xff_ignored_when_socket_outside_trusted_cidr (defense in depth)
    - middleware unit tests: window_allows_limit_then_rejects_next, window_rolls_after_window_elapses, prune_drops_stale_entries, key_is_lowercase_sha256_hex, xff_ignored_when_trusted_proxy_unset, xff_honored_when_socket_inside_trusted_cidr, xff_ignored_when_socket_outside_trusted_cidr
    - config: rate_limit_defaults_and_trusted_proxy_validation (30/60 defaults, CIDR + zero-param fail-fast naming keys)
---

# Plan 01-04: Per-IP Rate Limiting (SEC-03) + Phase Acceptance Hardening

**Status: COMPLETE** · requirements: SEC-03 · commits: `e85f396` (test RED), `107ac31` (feat GREEN)

## What was built

1. **Task 1 — limiter + 429 page.** `src/http/middleware.rs` ports MoriNet's
   `api_rate_check` fixed window verbatim (injected `now`, `map.retain` prune,
   std Mutex locked only inside the sync fn — never across await). Key =
   lowercase sha256 hex of the socket IP; `X-Forwarded-For` leftmost entry is
   consulted only when `[server] trusted_proxy` (CIDR) is set AND the socket
   peer falls inside it. Applied as the OUTERMOST `from_fn_with_state` layer on
   the single public Router in `build_router` — runs before every handler and
   before any DB write. 429 renders `templates/rate_limited.html` (UI-SPEC
   Page 4 copy, meta refresh = Retry-After seconds); the log line carries
   method/path/status/hex-key only. Config: `rate_limit_rpm` (30),
   `rate_limit_window_secs` (60), `trusted_proxy` (validated at `resolve`,
   offending key named).
2. **Task 2 — acceptance suite.** `tests/rate_limit.rs` (5 tests: burst,
   booking-path limit, XFF-spoof bypass impossible, trusted-proxy rotation,
   socket-outside-CIDR defense). `tests/walking_skeleton.rs`:
   `full_boot_acceptance` (spawn `CARGO_BIN_EXE_bookie` on an ephemeral port
   with a temp-dir TOML config → poll → book over raw std::net HTTP/1.1 →
   confirmation → read-back → SIGTERM exit 0) and
   `concurrent_claim_exactly_one_winner` (tokio::join! two POSTs → exactly
   one 303 + one 409, `SELECT COUNT(*) FROM bookings` = 1).

## Test counts

| Suite | Tests | Result |
|---|---|---|
| lib unit (incl. 7 middleware + 1 config new) | 44 | pass |
| tests/rate_limit.rs | 5 | pass |
| tests/time_model.rs | 10 | pass |
| tests/ui_contract.rs | 10 | pass |
| tests/walking_skeleton.rs (2 new) | 11 | pass |
| **Total** | **80** | **0 failed / 0 ignored** (baseline 65, +15) |

`cargo build` ✓ · `cargo fmt --check` ✓ · `cargo clippy --all-targets -- -D warnings` ✓

## ROADMAP cross-check — Phase 1 success criteria → passing tests

| # | Success criterion (abridged) | Proven by |
|---|---|---|
| 1 | Binary + TOML/env config boots, self-migrates SQLite WAL, full v1 schema incl. partial unique index + outbox/token tables | `full_boot_acceptance` (real binary spawn→book→SIGTERM 0), `wal_on_live_db`, `migrations_create_all_tables` (all 9 tables + ux_bookings_slot WHERE clause) |
| 2 | Slot page shows host-zone slots in visitor's auto-detected tz with visible manual override | `cross_zone_booking_stores_host_wall_clock`, `visitor_day_boundaries`, `tz_cookie_set_on_query`, ui_contract tz-selector/day-strip tests |
| 3 | name/email/notes(+attendees) booking persisted; event types + weekly hours seeded via config | `end_to_end_booking`, `confirmation_video_attendees_ics_and_foreign_404` (attendees_json), `double_book_returns_409` (count=1), boot seed tests in `end_to_end_booking` (boot_open seeds from config.toml) |
| 4 | local wall-clock + zone_id stored (UTC derived); DST gap/ambiguous excluded (EU/US/Asia/Kolkata) | `cross_zone_booking_stores_host_wall_clock` + full time_model.rs DST suite (10 tests, 01-02) |
| 5 | Public routes rate-limited; burst rejected with 429 before the booking path | all 5 tests/rate_limit.rs (incl. `post_book_path_is_limited_before_handler` proving pre-handler rejection) |

## Deviations from plan

- **`std::net::IpNet` is unstable** — plan's "std IpNet-style check … manual
  mask — no new dependency" branch taken: hand-rolled `config::Cidr`
  (parse + prefix-mask `contains`), unit-covered via resolve validation +
  middleware client_ip tests.
- **`ConnectInfo<SocketAddr>` instead of `<IpAddr>`** — axum 0.8 only
  implements `Connected` for `SocketAddr` on `TcpListener`; `client_ip`
  extracts `.0.ip()`. Production `main.rs` now uses
  `into_make_service_with_connect_info::<SocketAddr>()` (required for
  per-client buckets; plan implied socket IP but did not list the main.rs
  serve call change).
- **/static/* kept inside the limiter** (plan allowed either): one wrap, no
  escape hatch, documented in `build_router`.
- **full_boot_acceptance picks the first weekday after today (host zone)**
  and extracts the slot value from the served HTML — the spawned binary runs
  the real clock, so a fixed slot string would fail on weekends/nights.

## Notes for next executor / phase verifier

- **Limiter defaults in test configs:** `tests/common/mod.rs::test_file_config()`
  sets `rate_limit_rpm = 100_000` (permissive) — the spine (walking_skeleton,
  ui_contract, time_model) never trips the limiter. Any new router test that
  needs the REAL default must construct its own FileConfig (default is 30/60).
  `tests/rate_limit.rs` lowers rpm per test via `limiter_cfg()`.
- oneshot router tests have no socket → all requests share the unspecified-IP
  bucket unless a `ConnectInfo<SocketAddr>` extension is inserted (see
  `get_as`/`post_book_as` helpers).
- `full_boot_acceptance` is a plain `#[test]` (pure std: spawn, poll, TcpStream,
  kill -TERM) — no tokio runtime involved; safe under `cargo test` parallelism
  (ephemeral port probe per run).

## Lessons

- Check crate-surface assumptions before writing code: `std::net::IpNet`
  (unstable) and axum 0.8's `Connected` impl set both bit the plan's sketch;
  the plan's "manual mask, no new dependency" escape hatch was the right call.
- A limiter keyed on `ConnectInfo` is silently single-bucket if the server
  forgets `into_make_service_with_connect_info` — wire it in the same commit
  as the middleware and assert per-client behavior in an integration test.
- Spawning the real binary in tests (CARGO_BIN_EXE_*) catches wiring gaps
  (ConnectInfo, graceful shutdown) that oneshot router tests structurally
  cannot see.
