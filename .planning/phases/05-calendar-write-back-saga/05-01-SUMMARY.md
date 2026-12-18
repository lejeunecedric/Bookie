---
one_liner: "Phase 5 write-back implementation completed and verified by the full project gate."
requirements_completed: [CAL-04, CAL-05, CAL-06]
---

# Plan 05-01 SUMMARY — Write-Back Schema Foundation (Migration 0009 + Pointer Accessors)

**Status:** COMPLETE · **Gate:** cargo fmt --check OK · clippy --all-targets -D warnings OK (exit 0) · cargo test 287 passed / 0 failed / 0 ignored (baseline 283 + 4 new; 0 ignored invariant held)

## What was built (per task)

### Task 1 — migrations/0009_calendar_writeback.sql + count-guard eight→nine
- New migration, plain additive 0005 idiom, NO rebuild, exactly ONE CHECK (the reconcile `kind` CHECK on the NEW table):
  - `ALTER TABLE bookings ADD COLUMN calendar_href TEXT` (D-27, nullable, no constraint)
  - `ALTER TABLE bookings ADD COLUMN calendar_etag TEXT` (D-31/TM-P5-04, byte-for-byte, no normalization)
  - `ALTER TABLE calendars ADD COLUMN write_back INTEGER NOT NULL DEFAULT 0` (D-28 fail-safe default)
  - `CREATE TABLE IF NOT EXISTS calendar_reconcile_issues` (id, nullable booking_id REFERENCES bookings(id) ON DELETE CASCADE, kind CHECK ('orphan','ghost'), uid, detail, created_at) + `CREATE UNIQUE INDEX ux_reconcile_issue ON (COALESCE(booking_id, 0), kind, uid)` (upsert key for 05-07)
  - Header records PD-46: 0009 is the LAST Phase-5 migration.
- `migration_version_count_is_eight` renamed to `migration_version_count_is_nine` in tests/caldav_seeding.rs, asserts 9, comment extended (0009 = last Phase-5 migration).
- Acceptance checks: `ls migrations/ | wc -l` = 9; all four identifiers grep-present; `grep -c CHECK` = 1; no `migration_version_count_is_eight` remains in tests/.

### Task 2 — src/db/models.rs accessors + tests/calendar_writeback_store.rs
- `BookingRow` gains `calendar_href: Option<String>` / `calendar_etag: Option<String>`; all four BookingRow SELECT column lists + the `insert_booking` RETURNING list updated.
- New exported accessors (all bind-only, verbatim passthrough — no TRIM/REPLACE/UPPER anywhere in the etag path):
  - `set_calendar_pointer(exec, booking_id, href, etag)` — plain UPDATE, both binds untouched
  - `clear_calendar_pointer(pool, booking_id)` — both columns NULL
  - `calendar_pointer(pool, booking_id) -> Result<Option<(String, String)>>` — None when either column NULL (fail closed)
  - `write_back_calendars(pool) -> Result<Vec<(i64, String, Option<String>)>>` — (id, url, display_name) WHERE write_back = 1
- New test file tests/calendar_writeback_store.rs with 4 tests: `pointer_roundtrip_is_null_by_default`, `etag_roundtrip_is_verbatim` (odd etag `W/"odd \"value\" with spaces"` + percent-encoded unicode href round-trip byte-identical; second set overwrites both), `clear_pointer_sets_both_null`, `write_back_defaults_to_zero` (SQL-seeded calendars all write_back=0; write_back_calendars empty). No `#[ignore]`, no `expect(&format!(...))`.
- This models.rs touch forces the sqlx `migrate!` re-embed; the runtime NULL-pointer insert test proves the 0009 embed is live (would fail loudly on a stale embed).

## RED/GREEN evidence (exact lines)

- **Task 1 RED** (renamed test asserting 9 before migration existed):
  `assertion `left == right` failed: expected exactly 9 embedded migrations` — `left: 8` / `right: 9` at tests/caldav_seeding.rs:263; `test result: FAILED. 0 passed; 1 failed; 0 ignored`
- **Task 1 GREEN** (after creating 0009): `test migration_version_count_is_nine ... ok` / `test result: ok. 1 passed; 0 failed; 0 ignored`
- **Task 2 RED** (test file written before models.rs change): compile errors `error[E0425]: cannot find function `set_calendar_pointer` in module `models`` (+ same for `clear_calendar_pointer`, `calendar_pointer`, `write_back_calendars`); `error: could not compile `bookie` (test "calendar_writeback_store") due to 14 previous errors`
- **Task 2 GREEN** (after models.rs + construction-site updates): all four tests pass — `test result: ok. 4 passed; 0 failed; 0 ignored` in tests/calendar_writeback_store.rs
- **Full gate GREEN**: `cargo test` exit 0, summed `test result` lines → passed=287 failed=0 ignored=0; clippy --all-targets -D warnings exit 0; cargo fmt --check clean.

## Test names added
- `migration_version_count_is_nine` (renamed from `..._is_eight`) — tests/caldav_seeding.rs
- `pointer_roundtrip_is_null_by_default` — tests/calendar_writeback_store.rs
- `etag_roundtrip_is_verbatim` — tests/calendar_writeback_store.rs
- `clear_pointer_sets_both_null` — tests/calendar_writeback_store.rs
- `write_back_defaults_to_zero` — tests/calendar_writeback_store.rs

## Files touched
- migrations/0009_calendar_writeback.sql (new)
- src/db/models.rs (BookingRow fields, 5 column lists, 4 accessors)
- tests/caldav_seeding.rs (count-guard rename + assert 9 + comment)
- tests/calendar_writeback_store.rs (new)
- src/ics.rs, tests/email_render.rs (compile-forced: BookingRow literal construction sites gained `calendar_href: None, calendar_etag: None` — the plan's Task 2 action mandates "every construction site updated")

## Commit
- See commit hash in the orchestrator tracking (single atomic commit, not pushed).

## Deviations from the plan
- src/ics.rs and tests/email_render.rs were touched (2-line additions each). They are not in the files_modified frontmatter, but the plan's Task 2 action explicitly requires updating every BookingRow literal construction site; without this the crate does not compile. No behavioral change to those files.
- No other deviations. No CHECK widening found anywhere (the PD-46 verify step passed: no 12-step rebuild needed, no escalation).

## Notes for the orchestrator
- 0009 is the LAST Phase-5 migration (PD-46); no later plan may add one or the count guard moves again.
- The `calendar_reconcile_issues` table has NO Phase-5 consumer (detection-only, D-32); 05-07 writes rows, auto-delete is Phase 6+.
- Baseline moved 283 → 287 passed (4 new store tests), 0 failed, 0 ignored.
