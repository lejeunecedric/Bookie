---
plan: 04-01
phase: 04-email-durable-outbox
status: complete
one_liner: "Durable outbox foundation: migration 0008 (status CHECK widened to 'sending' via 12-step rebuild + ux_outbox_one_shot partial unique index) and src/db/outbox.rs store layer (seed_one_shot / seed_notice / claim / mark_done / mark_retry / mark_dead / due_rows / recover_orphans, PD-31 backoff constants), wired into boot_open for crash-orphan recovery."
requirements_completed: [MAIL-05, MAIL-03]
tests_passed: 222
tests_baseline: 216
commits:
  - "feat(04-01): migration 0008 — widen outbox status CHECK to 'sending' + ux_outbox_one_shot partial unique index (D-21/D-22)"
  - "feat(04-01): outbox store layer (seed/claim/due/resolve + PD-31 backoff) + boot orphan recovery (D-22, MAIL-03/MAIL-05)"
---

# Plan 04-01 SUMMARY — Durable Outbox Foundation

## What was built

### Task 1 — Migration 0008 (`migrations/0008_outbox_sending_status.sql`)

12-step table rebuild copied from the proven `0006_kmeet_video_mode.sql` idiom:
`-- no-transaction` header on line 1, `PRAGMA foreign_keys=OFF`, own atomic
`BEGIN/COMMIT`, `DROP TABLE IF EXISTS email_outbox_new` re-run guard,
INSERT-SELECT preserving every column (id included, so AUTOINCREMENT sequence
and FK references stay intact), DROP + RENAME back, `ix_outbox_due (status,
next_retry_at)` recreated, and the NEW partial unique index:

- `ux_outbox_one_shot ON email_outbox (booking_id, kind) WHERE kind IN ('confirmation','reminder_24h','reminder_1h')` — one-shot kinds unique per booking at the DATABASE level (TM-P4-01); cancellation/reschedule intentionally non-unique (D-21).
- status CHECK widened `('pending','done','dead')` → `('pending','sending','done','dead')` — the only semantic change; all pre-existing rows survive (old statuses are a subset).
- `kind` column comment updated to the Phase-4 vocabulary (free TEXT, no rebuild needed — D-21).

`tests/caldav_seeding.rs`: `migration_version_count_is_seven` renamed to
`migration_version_count_is_eight`, asserts 8, comment extended (scope-guard
spirit kept; 0008's arrival noted). Same commit as the migration, per the
known pitfall.

### Task 2 — `src/db/outbox.rs` store layer + boot wiring + tests

New module wired via `pub mod outbox;` in `src/db/mod.rs`. Never imports axum
(lib module rule). SQL lives here; datetimes are `DateTime<Utc>` at the API
boundary, stored/compared as `DATETIME_FMT` strings (chrono-formatted, NOT
SQLite `datetime('now')` — space separator would break the lexicographic
comparison invariant; see Decisions).

Public surface (all return `crate::db::Result`):

- `seed_one_shot(exec, booking_id, kind, next_retry_at)` — INSERT OR IGNORE against the partial unique index; duplicate one-shot seeds no-op (D-21, TM-P4-01). Executor-generic like models.rs so the 04-04 claim transaction can seed inside its tx.
- `seed_notice(exec, booking_id, kind, now)` — plain INSERT, immediately due, repeatable per booking.
- `claim(pool, id) -> u64` — `UPDATE email_outbox SET status='sending', attempts=attempts+1 WHERE id = ? AND status='pending'`; rows_affected IS the verdict (1 = own it, 0 = someone else won; caller MUST skip sending on 0). The D-22 claim-before-send primitive.
- `mark_done(pool, id, now)` — status='done' + sent_at.
- `mark_retry(pool, id, now, last_error)` — status='pending', next_retry_at = now + BACKOFF_SECS[attempts-1] (index clamped defensively), last_error = caller's sanitized string.
- `mark_dead(pool, id, last_error)` — status='dead' + last_error, never dropped silently (D-23).
- `due_rows(pool, now, limit) -> Vec<OutboxRow>` — `status='pending' AND next_retry_at <= ?`, ORDER BY next_retry_at, LIMIT; 'sending' rows excluded forever (D-22). Served by ix_outbox_due.
- `recover_orphans(pool) -> u64` — every 'sending' row → 'dead' with last_error='interrupted by restart'; count for the boot log (TM-P4-02).
- `pub const BACKOFF_SECS: [u64; 4] = [60, 300, 900, 3600];` and `pub const MAX_ATTEMPTS: u64 = 5;` — PD-31, single home (this module).
- `pub struct OutboxRow` (FromRow): id, booking_id, kind, status, attempts, next_retry_at, last_error, sent_at.

`src/lib.rs` `boot_open`: `outbox::recover_orphans` called immediately after
`Store::connect`, BEFORE the seeders. Ok(0) silent, Ok(n) warn with count,
Err warn-and-continue (boot-fail vs boot-warn split respected — recovery
failure must not brick boot).

## Tests added (`tests/outbox_store.rs`, 6 tests — all named in the plan)

- `claim_is_atomic_single_winner` — claim twice: verdicts 1 then 0; status 'sending'; attempts exactly 1.
- `one_shot_kinds_dedup_via_unique_index` — confirmation seeded twice → COUNT 1 (index is the arbiter); cancellation twice → COUNT 2 (non-unique by design).
- `retry_then_dead_per_backoff_schedule` — loops all four BACKOFF_SECS entries asserting exact next_retry_at offsets and last_error preservation; 5th claim → attempts == MAX_ATTEMPTS; mark_dead → 'dead' + last_error kept.
- `due_rows_selects_only_pending_past_due` — done + future-pending excluded; past-due pending included; ordering by next_retry_at; LIMIT honored.
- `recover_orphans_flips_sending_to_dead` — direct status='sending' INSERTs (also the runtime proof that 0008's widened CHECK is live — a stale migrate! embed fails HERE loudly); orphans dead + annotated; pending/done untouched; count matches.
- `boot_open_recovers_orphans` — temp-dir file store, orphan planted pre-boot, production `boot_open` drives recovery: row is 'dead' with 'interrupted by restart'.

## RED / GREEN evidence (TDD contract)

- Task 1 RED: renamed test run BEFORE the migration existed → `assertion left == right failed: expected exactly 8 embedded migrations / left: 7 / right: 8`, `test result: FAILED`. GREEN after adding `migrations/0008_outbox_sending_status.sql` + touching `src/db/mod.rs` (mtime-only; forces the migrate! re-embed per the documented pitfall) → `migration_version_count_is_eight ... ok`.
- Task 2 RED: `cargo test --test outbox_store` before `src/db/outbox.rs` existed → `error[E0432]: unresolved import bookie::db::outbox` + `error[E0308]: mismatched types` (compile-error RED against the not-yet-written module, legitimate per the contract). Interim RED during implementation: E0308 tuple-pattern bug in the test itself (`let (counts,): (i64,i64,i64,i64)` — one-element pattern, four-element annotation), fixed to `let counts: (...)`. GREEN after writing the module + wiring: `6 passed; 0 failed; 0 ignored`.
- Full-suite GREEN after each commit: fmt 0, clippy --all-targets -D warnings 0, aggregated `cargo test` = 222 passed / 0 failed / 0 ignored (baseline 216 + 6 new).

## Deviations

- None of substance. Two executor-discretion calls the plan explicitly left open ("signatures at executor's discretion, behavior locked"):
  - `seed_notice` takes a `now: DateTime<Utc>` parameter instead of embedding SQLite `datetime('now')`. Behavior (immediately due, repeatable) is unchanged; the parameter exists so every stored timestamp uses the single DATETIME_FMT format (see Decisions).
  - `claim(pool, id)` drops the plan sketch's `now` parameter — the locked UPDATE touches no timestamp column, so a now would be dead weight. Behavior identical.
  - `mark_dead(pool, id, last_error)` likewise drops the sketch's `now` (no timestamp written on the dead transition).
- The inline lint tool emitted false E0670 "async fn not permitted in Rust 2015" echoes on every Rust edit — ignored per the briefed pitfall; cargo was the source of truth throughout.

## Decisions

- **chrono-formatted timestamps everywhere, never SQLite `datetime('now')` in new code.** The column DEFAULT in 0003/0008 remains `datetime('now')` (space separator, 'YYYY-MM-DD HH:MM:SS'), but `due_rows` compares `next_retry_at <= ?` lexicographically against a `DATETIME_FMT` ('T'-separated) binding. Space-separated values sort BEFORE any 'T'-separated value on the same date prefix, which would silently widen the due window. Every writer in `src/db/outbox.rs` therefore formats through chrono with `DATETIME_FMT`. The 0006/0003 defaults only affect rows inserted without an explicit next_retry_at — no production writer does that once 04-04/04-06 land.
- **`mark_retry` reads `attempts` from the row rather than computing the offset from the claim result.** The claim already bumped attempts; re-reading keeps the backoff index authoritative even if a future caller retries without a fresh claim. The index is clamped to `BACKOFF_SECS.len()-1` defensively per the plan.
- **Orphan recovery runs BEFORE the seeders in `boot_open`.** Ordering is immaterial functionally (independent tables), but recovering first means no code path between connect and recovery can observe 'sending' rows as live.
- **`OutboxRow` exposes all eight columns** including attempts/last_error/sent_at — the drain (04-06) needs attempts for the dead-vs-retry decision and last_error for observability; a narrower struct would force a re-query.

## Lessons

- The migrate! re-embed pitfall is real and the touch-a-src-file workaround works: adding only `migrations/0008_*.sql` left the embed at 7; `touch src/db/mod.rs` before `cargo test` forced re-embed and the count test went green. Task 2's src changes would have forced it anyway, but Task 1 was tested standalone.
- The widened CHECK is self-proving: any test that INSERTs status='sending' fails loudly on a stale embed. `recover_orphans_flips_sending_to_dead` carries that proof.
- sqlx `query_as` with a multi-column SELECT needs a plain tuple type annotation (`let counts: (i64, i64, i64, i64)`), not the one-element destructure pattern used for single columns.

## Notes for next executor

Exact seams later Phase-4 plans build on:

- The store layer lives in module `bookie::db::outbox` (file src/db/outbox.rs). Public items: functions `seed_one_shot`, `seed_notice`, `claim`, `mark_done`, `mark_retry`, `mark_dead`, `due_rows`, `recover_orphans`; constants `BACKOFF_SECS` (array of four u64 seconds: 60, 300, 900, 3600) and `MAX_ATTEMPTS` (u64, value 5); struct `OutboxRow` with fields id, booking_id, kind, status, attempts (i64), next_retry_at (String), last_error (Option of String), sent_at (Option of String).
- Datetime convention: pass `chrono DateTime<Utc>` at the API boundary; the module formats with `models::DATETIME_FMT` internally. Do NOT introduce SQLite `datetime('now')` writes to next_retry_at/sent_at — lexicographic comparison in `due_rows` assumes the single T-separated format.
- `seed_one_shot` and `seed_notice` are Executor-generic (they accept a pool or a transaction reference), so plan 04-04 can seed reminder rows inside the booking claim transaction (BEGIN IMMEDIATE) as D-21 requires. `claim`, `mark_done`, `mark_retry`, `mark_dead`, `due_rows`, `recover_orphans` take a plain pool reference — `claim` must COMMIT before any SMTP call; never hold it inside a transaction that spans the send.
- The drain contract for 04-06: select with `due_rows(pool, now, limit)`, then for each row `claim(pool, row.id)`; rows_affected 1 means send, 0 means skip (another consumer won). On success `mark_done(pool, id, now)`. On failure with attempts less than `MAX_ATTEMPTS`, `mark_retry(pool, id, now, sanitized_error)`; at `MAX_ATTEMPTS`, `mark_dead(pool, id, sanitized_error)` — the dead-vs-retry decision reads `row.attempts` from the OutboxRow (claim increments it, so after a successful claim the row's attempts is the attempt number just made).
- Kind vocabulary is free TEXT enforced only by the partial unique index for the three one-shot kinds ('confirmation', 'reminder_24h', 'reminder_1h'); 'cancellation' and 'reschedule' are repeatable per booking. A duplicate one-shot INSERT OR IGNORE no-ops silently — seeding code should not treat rows_affected 0 from a seed as an error.
- Boot sequence: `boot_open` in src/lib.rs already calls `outbox::recover_orphans` right after connect and before seeders, warn-and-continue on error. Tests that drive production boot get orphan recovery for free.
- The migration-count guard test now reads `migration_version_count_is_eight` in tests/caldav_seeding.rs; any future migration in this phase must bump it again in the same commit.
- Test harness: `tests/outbox_store.rs` has local helpers `fixture_store` (memory store + 30min event type + one fixture booking) and `make_booking`; reuse the `common` module's `memory_store_seeded`, `temp_dir`, `test_runtime_config`, `test_file_config`, `fixed_now` (Monday 2026-12-07 08:00 UTC).