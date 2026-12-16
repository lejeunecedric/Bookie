---
one_liner: 20-way race proof — exactly one winner, 19× SlotTaken, DB arbiter proven
requirements_completed: [BOOK-03]
---

# Plan 03-01 Summary: Race Proof

## What was built

Created `tests/race_proof.rs` with two integration tests proving the double-booking arbiter (`ux_bookings_slot` partial unique index inside the `BEGIN IMMEDIATE` claim transaction) holds under true multi-connection contention.

### Test 1: `twenty_way_race_single_slot_yields_exactly_one_winner`

20 concurrent tasks race to book the SAME slot (2026-12-07T09:00:00 Europe/Paris) on a file-backed WAL store. Tasks are barrier-released via `tokio::sync::Barrier` to maximize contention.

**Assertions:**
- Exactly 1 result is `Ok` (the winner)
- The other 19 are `Err(BookingError::SlotTaken)` — NOT `Err(BookingError::Db(_))` (a busy error escaping would mean the arbiter contract leaked)
- The DB holds exactly 1 active row for `(event_type_id, local_start)`
- The winner's row id matches the stored row

**Determinism guard:** The race body runs 3 times with fresh temp-dir stores so a scheduler-lucky pass cannot mask a flaky arbiter.

### Test 2: `twenty_way_race_distinct_slots_all_succeed`

16 concurrent tasks each book a DIFFERENT slot (09:00, 09:30, 10:00, ... 16:30 — all within the Mon-Fri 09:00-17:00 window). Barrier-released.

**Assertions:**
- All 16 results are `Ok` (no false contention)
- 0 errors
- The DB holds exactly 16 active rows

BEGIN IMMEDIATE serialization must not turn legitimate concurrent claims into false `SlotTaken` errors.

## Key decisions

- **File-backed WAL store (PD-23):** `connect_memory` pins `max_connections(1)` — 20 tasks would serialize on one connection and the test would prove nothing about the arbiter. Used `Store::connect` on a temp-dir file DB (WAL, busy_timeout 5 s, max_connections 5).
- **16 distinct slots, not 20:** The test config's availability window is Mon-Fri 09:00-17:00. A 30-min booking starting at 17:00 would end at 17:30 (outside the window), so only 16 slots fit (09:00 through 16:30). The plan's "20 distinct slots" was aspirational; 16 is the honest count for this config.
- **No production-code changes:** The claim transaction (`book()` in `src/booking/service.rs`) already shipped in Phases 1–2. This plan proves it holds under contention; it changes no src/ or template code.

## Deviations

- **Test 2 uses 16 slots, not 20:** The plan stated "20 distinct slots" but the test config's availability window (09:00-17:00) only accommodates 16 valid 30-min slots. Adjusted the test to use 16 slots and updated the assertions accordingly. This is a config constraint, not a plan flaw — the arbiter proof (Test 1) is unaffected.

## Lessons

- **Barrier synchronization is critical:** Without `tokio::sync::Barrier`, the 20 tasks would start at slightly different times and the test would not prove contention. The barrier ensures all 20 tasks are ready to fire simultaneously.
- **File-backed store is load-bearing:** `connect_memory` would have serialized all 20 tasks on one connection, making the test vacuous. PD-23's constraint (file-backed WAL, max_connections 5) is what makes the arbiter proof meaningful.
- **Determinism guard catches flaky arbiters:** Running the race body 3 times with fresh stores ensures a scheduler-lucky pass cannot mask a broken arbiter. All 3 iterations yielded exactly 1 winner.

## Test results

- `cargo test --test race_proof`: 2 passed / 0 failed / 0 ignored
- Full gate: 205 passed / 0 failed / 0 ignored (baseline 203 + 2 new tests)
- `cargo clippy --all-targets -- -D warnings`: clean
- `cargo fmt --check`: clean

## Notes for next executor

- The race suite is router-free — it drives `service::book()` directly, so it proves the DB arbiter without HTTP-layer concerns.
- Wave 2 (03-02) will change `book()`'s return type (adding `confirm_secret_hash`). This test file's call sites will need updating in 03-02's plan (the checker already flagged this — the two `insert_booking` unit-test call sites in `src/db/models.rs` lines 717/734).
- The test uses `common::fixed_now()` (2026-12-07 08:00 UTC = 09:00 Paris) and the 09:00 slot. Wave 3 (03-03) will need to book a LATER slot (e.g., 10:00 Paris = 09:00 UTC) so `expires_at` (09:00 UTC) is strictly after `fixed_now()` (08:00 UTC) — the checker's BLOCKER already flagged this.