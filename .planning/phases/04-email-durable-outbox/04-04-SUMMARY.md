---
one_liner: Booking claim transaction now seeds confirmation + reminder outbox rows atomically, gated by PD-39 config flags and PD-37 fire-time guards
requirements_completed:
  - MAIL-01
  - MAIL-03
  - MAIL-05
---

# 04-04 SUMMARY — Booking Outbox Seeding

## What was built

`service::book` (src/booking/service.rs) gained a sixth parameter, `seed_policy: OutboxSeedPolicy`, and seeds one-shot outbox rows **inside the existing BEGIN IMMEDIATE claim transaction**, on the same executor (`&mut *tx`) as the booking INSERT, before commit:

- **confirmation** — seeded whenever `policy.confirmation`, with `next_retry_at = now` (locked decision: due immediately, the ≤60 s tick delivers it).
- **reminder_24h / reminder_1h** — seeded only when `policy.reminders` AND the fire time (`utc_start − 24 h`, `utc_start − 1 h`) is strictly greater than `now` (PD-37: a meeting booked inside 24 h gets no stale reminder; inside 1 h gets neither).

All seeding goes through the existing Executor-generic `db::outbox::seed_one_shot` (INSERT OR IGNORE), so `ux_outbox_one_shot` dedups by (booking_id, kind) — no new SQL, no new migration.

**OutboxSeedPolicy** (defined in src/booking/service.rs, next to `book()`): two bool fields, `confirmation` and `reminders`, with `from_email_section(&EmailSection)` deriving both from the 04-03 `[email.*] enabled` flags (PD-39 — disabled kinds create NO rows at seed time; there is no drain-side skipping) and `all_enabled()` for callers that don't exercise the flags.

The http handler (src/http/public.rs) derives the policy from `state.cfg.email` at the boundary and passes it down. `tests/race_proof.rs` call sites updated with `all_enabled()`; assertions untouched. The in-file `book_at` test helper in service.rs updated likewise.

Seeding failure fails the whole booking (the `?` on `seed_one_shot` propagates out of the transaction closure → tx dropped → rollback; TM-P4-11). Logging is `tracing::debug!` with booking id + seeded kinds only — never attendee data (TM-P4-13). No SMTP, no sending anywhere (MAIL-05).

## Test names added (tests/outbox_seeding.rs, 5 tests)

1. `booking_seeds_confirmation_and_reminders` — far slot (next day+): exactly 3 rows; confirmation due at `now`, reminders at start−24 h / start−1 h.
2. `near_slot_seeds_confirmation_only` — slot ~3 h out: confirmation + reminder_1h only (PD-37 guard on reminder_24h).
3. `disabled_kinds_seed_no_rows` — confirmation flag off → 0 rows; reminders flag off → confirmation only (PD-39).
4. `failed_booking_seeds_no_rows` — double-book the same slot: second POST gets 409 SlotTaken and the outbox still holds exactly the first booking's rows (rollback atomicity).
5. `one_shot_dedup_through_real_flow` — re-seeding an existing (booking, kind) pair via `seed_one_shot` directly is a no-op; row count and payloads unchanged (ux_outbox_one_shot).

All tests drive the real `POST /h/{slug}/{slug}/book` form flow through `router_for` + `memory_store_seeded` from tests/common/mod.rs (unmodified — disjoint-file rule vs 04-05 honored).

## RED / GREEN evidence

- **RED**: `cargo test --test outbox_seeding` before implementation → `test result: FAILED. 0 passed; 5 failed; 0 ignored`. Every failure was an assertion like `expected exactly 3 seeded rows: []` — booking succeeded but no rows were seeded (the seeding code did not exist yet). One pre-RED compile error in my own test (`String` vs `&str` comparison on `next_retry_at`) was fixed before the true RED run; the false E0670 "async fn in Rust 2015" errors from the inline lint tool are a known tooling artifact (project is edition 2024) and were ignored per the executor brief — cargo compiled the file fine.
- **GREEN**: after the implementation commit, `cargo test --test outbox_seeding` → `5 passed; 0 failed`. `cargo test --test race_proof` → 2 passed (call-site-only change, assertions identical). `cargo test --test walking_skeleton` → 12 passed, unmodified.

## Gate

- `cargo fmt` — clean (run before staging).
- `cargo clippy --all-targets -- -D warnings` — clean.
- `cargo test` (full suite, output to file, exit code checked): **254 passed / 0 failed / 0 ignored** (baseline 249 + 5 new).

## Commits

- `aee698e` feat(04-04): seed confirmation + reminders in the booking claim transaction
- (follow-up) test(04-04): router-level acceptance tests for booking outbox seeding

## Deviations

- None material. Two notes: (1) `OutboxSeedPolicy` was placed in src/booking/service.rs next to `book()` rather than in src/db/outbox.rs — the plan said "next to the outbox module or in booking" (executor's choice); booking-local keeps the policy beside its only consumer and avoids a db→config dependency. (2) `tests/outbox_seeding.rs` was written before the implementation per the TDD contract, so the "test file" commit landed after the implementation commit; both are separate commits as required.
- `src/db/outbox.rs` needed no changes — `seed_one_shot` was already Executor-generic from 04-01, exactly as the plan anticipated ("if it only takes a pool, add a generic variant" — it didn't need one).

## Decisions

- **Policy struct location**: src/booking/service.rs, pub, with `from_email_section` + `all_enabled` constructors. The http boundary derives it from config; the service consumes it. This keeps PD-39 enforcement at seed time with zero config knowledge inside the db layer.
- **Confirmation `next_retry_at = now`**: the locked decision from 04-CONTEXT (D-22/D-24 era) — the drain tick picks it up within a minute of booking. Not exempt from PD-39 (flag-gated), but exempt from PD-37 (always in the past-or-now by design).
- **PD-37 comparison is strict (`>` now)**: a reminder whose fire time equals the booking instant is not seeded. In practice fire times are start−24 h / start−1 h and the slot must be strictly future, so equality is a degenerate edge; strictness matches the plan text.
- **Seeding errors propagate via `?` inside the tx closure**: no special error mapping — `BookingError::Db` already exists, and the rollback is the safety property (TM-P4-11). A seeding failure surfaces as a 500-ish Db error to the visitor, never a booked-without-email state.
- **`all_enabled()` helper instead of touching race_proof assertions**: minimal-diff call-site update, exactly as the plan prescribed.

## Lessons

- The inline lint tool's E0670/edition errors are persistent false positives on this repo; cargo is the only source of truth. Don't chase them.
- `seed_one_shot` taking a generic `Executor` from day one (04-01) made the in-transaction seeding a one-line-per-kind change — the plan's "if it only takes a pool" contingency never fired.
- Writing the acceptance tests against the real HTTP flow (not the service function directly) caught nothing unexpected but proves the whole path: form → handler → policy derivation → tx seeding → rollback on SlotTaken.

## Notes for next executor

- `service::book` signature is now: pool, req (NewBooking), zone, now, kmeet_host option, seed_policy (OutboxSeedPolicy, passed by value — it is Copy). Any new direct caller must pass a policy; `OutboxSeedPolicy::all_enabled()` exists for tests, `OutboxSeedPolicy::from_email_section` for the real boundary.
- Seeded kinds vocabulary is exactly the strings "confirmation", "reminder_24h", "reminder_1h" — 04-06's drain and 04-07's cancellation/reschedule seeding must use the same strings; the partial unique index ux_outbox_one_shot keys on (booking_id, kind) for one-shot kinds.
- Reminder fire times are derived at seed time from `utc_start` (the booking's UTC start): minus 24 hours and minus 1 hour, compared strictly greater than the booking `now`. Reschedule re-timing of reminders (if 04-07 does it) must delete/re-seed these rows — `models::move_booking_in_place` preserves booking_id but does NOT touch the outbox.
- The `seeded` kinds vector in book() is log-only (tracing::debug, booking id + kinds). If a later plan needs to know what was seeded, return it from book() rather than re-deriving.
- tests/common/mod.rs remains untouched by 04-04 (disjoint-file rule with 04-05 in the same wave). The new test file tests/outbox_seeding.rs uses only common helpers: router_for, memory_store_seeded, test_runtime_config, test_file_config, post_form, fixed_now.
- Gate state after this plan: 254 passed / 0 failed / 0 ignored; clippy clean with -D warnings on all targets.