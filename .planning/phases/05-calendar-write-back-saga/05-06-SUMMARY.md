---
one_liner: "Seed calendar_create/update/delete rows inside the booking, reschedule, and cancel transactions, gated at seed time by the D-28 write-back config."
requirements_completed: [CAL-04, CAL-05, CAL-06]
---

# Plan 05-06 SUMMARY — Booking-Transaction Seeding (D-29)

**Status:** COMPLETE · **Requirements:** CAL-04, CAL-05, CAL-06 · **Gate:** cargo fmt OK · cargo clippy --all-targets -- -D warnings OK · cargo test 349 passed / 0 failed / 0 ignored (33 `test result` lines; baseline 340 + 9 new).

## Task 1 — outbox helpers (commit 284503f)

- `src/db/outbox.rs` gained three executor-generic helpers, mirroring the `cancel_pending_reminders` / `retiming_pending_reminders` idioms:
  - `write_back_enabled(exec) -> Result<bool>` — the single seed-time gate vocabulary: `models::write_back_count == 1` (PD-39 applied to the D-28 config). Executor-generic (not pool-only) so the gate reads through the surrounding transaction.
  - `cancel_pending_calendar_rows(exec, booking_id) -> Result<u64>` — CR-01 calendar idiom: pending `calendar_create`/`calendar_update` → `dead` + static class `'booking cancelled'`; email kinds and done/dead rows never touched.
  - `retarget_pending_calendar_create(exec, booking_id) -> Result<u64>` — PD-36 UPDATE-not-reseed: pending `calendar_create` → `calendar_update` in place, attempts history preserved.
- `tests/calendar_seeding.rs` (Task-1 store-level tests): `cancel_retires_pending_calendar_rows_only`, `retarget_moves_pending_create_to_update`, `write_back_enabled_gate_follows_the_count`.

## Task 2 — seeding call sites (commit 60b08e1)

- `src/booking/service.rs book()`: `calendar_create` seeded via `seed_one_shot` INSIDE the same BEGIN IMMEDIATE claim transaction as the confirmation/reminder seeds, gated by `write_back_enabled(&mut *tx)`; the TM-P4-13 seeded-kinds log line picks up the new kind automatically (booking id + kinds only).
- `src/booking/service.rs reschedule()`: the write-back count and the calendar pointer are read as COMMITTED state BEFORE the move's write lock (`models::calendar_pointer` takes the pool; a second pool read inside BEGIN IMMEDIATE is not portable to every store). Inside the move transaction, next to the PD-36 reminder re-timing: (1) `retarget_pending_calendar_create` > 0 ⇒ done; (2) else pointer stored ⇒ `seed_notice("calendar_update")`; (3) else ⇒ `seed_one_shot("calendar_create")`. All three legs under the same gate.
- `src/http/public.rs cancel_booking`: inside the flip transaction, next to `cancel_pending_reminders` + the `cancellation` seed: gated `seed_notice("calendar_delete")` (unconditional-within-gate — the saga's no-pointer leg makes it an honest no-op) + `cancel_pending_calendar_rows` retirement.
- `tests/calendar_seeding.rs` flow tests (write-back ENABLED fixture = connection + calendars row with `write_back = 1` seeded directly): `book_seeds_calendar_create_atomically` (enabled + disabled fixtures), `reschedule_retargets_pending_create`, `reschedule_seeds_update_when_pointer_stored`, `reschedule_recreates_when_pointer_missing`, `cancel_seeds_delete_and_retires_pending`, `default_config_seeds_no_calendar_rows` (full book/reschedule/cancel cycle ⇒ zero `calendar_%` rows).

## RED/GREEN evidence

- **Task 1 RED:** `error[E0425]: cannot find function cancel_pending_calendar_rows / retarget_pending_calendar_create / write_back_enabled in module outbox`.
- **Task 1 GREEN:** `test result: ok. 3 passed; 0 failed`.
- **Task 2 RED:** 4 passed / 5 failed — `book_seeds_calendar_create_atomically`, `reschedule_retargets_pending_create`, `reschedule_seeds_update_when_pointer_stored`, `reschedule_recreates_when_pointer_missing`, `cancel_seeds_delete_and_retires_pending` failing on missing seeds; the three Task-1 helper tests and `default_config_seeds_no_calendar_rows` already green.
- **Task 2 GREEN:** `test result: ok. 9 passed; 0 failed` for `calendar_seeding`; regression suites `outbox_seeding` (9), `notifications` (5), `race_proof` (2), `self_service` (18), `walking_skeleton` (12) all green unmodified.

## Final gate

- `cargo fmt -- --check`: exit 0.
- `cargo clippy --all-targets -- -D warnings`: exit 0.
- `cargo test`: exit 0; all 33 `test result` lines aggregated to **349 passed / 0 failed / 0 ignored**.
- Source checks: `calendar_create` present in `src/booking/service.rs` (book seed at :271, reschedule legs at :494-517 — all inside their BEGIN IMMEDIATE blocks); `calendar_delete` + `cancel_pending_calendar_rows` present in `src/http/public.rs` (:1128-1130, inside the flip transaction); `kind IN ('calendar_create', 'calendar_update')` names exactly the calendar kinds in the retirement UPDATE.

## Commits

- `284503f` — `feat(05-06): add calendar outbox helpers (retire, retarget, write-back gate)` (Task 1).
- `60b08e1` — `feat(05-06): seed calendar rows in booking/reschedule/cancel transactions` (Task 2).

## Files

- `src/db/outbox.rs`, `src/booking/service.rs`, `src/http/public.rs`, `tests/calendar_seeding.rs` (new).

## Deviations

- `write_back_enabled` is executor-generic rather than pool-only (the plan allowed the executor's choice; it lets the gate read through the surrounding transaction in book()/cancel, and the pool in reschedule()).
- In `reschedule()`, the write-back count and the calendar pointer are read as COMMITTED state BEFORE the move's BEGIN IMMEDIATE (the plan's "gate reflects committed state" semantics; `models::calendar_pointer` is pool-only and a second pool read inside the write tx is not portable to every store). The in-tx retarget leg remains authoritative for the row state.
- One extra store-level test (`write_back_enabled_gate_follows_the_count`) beyond the two named Task-1 tests, to pin the gate contract.
- No dependencies, web research, model changes, pushes, or `.planning` edits other than this requested SUMMARY (left uncommitted).

## Notes for the next executor

- Reconciliation is 05-07; e2e tests are 05-08. The saga (05-05) already consumes `calendar_create`/`calendar_update`/`calendar_delete` rows — the no-pointer `calendar_delete` leg resolves as an honest no-op there.
- The summary file is intentionally not committed.
