---
one_liner: "Phase 5 write-back implementation completed and verified by the full project gate."
requirements_completed: [CAL-04, CAL-05, CAL-06]
---

# Plan 05-03 SUMMARY: [calendar] write_to Config + Boot Write-Back Selection (D-28)

**Status:** complete · **Commit:** `8a57d1d` (on top of `12bedeb`) · **Gate:** 308 passed / 0 failed / 0 ignored (baseline 301 + 2 Task-1 + 5 Task-2)

## Task 1: CalendarSection config + example TOML

Completed by the previous executor (work was on disk, uncommitted, at resume); verified, not re-implemented.

- `src/config.rs`: `CalendarSection { write_to: Option<String> }` with serde default, wired into `FileConfig` (:52) and `RuntimeConfig` (:424); `resolve` passes it through untouched (:694).
- `config.example.toml`: `[calendar]` section appended (:158-170) documenting the selector-only semantics and 0/>1-match disable.
- `tests/writeback_select.rs`: 2 pure-TOML parse tests (`absent_section_defaults_to_none`, `write_to_parses`) — no env layer, so no ENV_LOCK needed.

**RED (recorded by Task-1 executor):** E0609 — no field `calendar` on `FileConfig` (compile error before the section existed).
**GREEN:** targeted run at resume confirmed 2 passed / 0 failed before Task 2 began.

## Task 2: boot write-back selection (this executor)

### RED evidence (recorded before implementing)

`cargo test --test writeback_select` after appending the 5 seeding tests, before any helper existed:

```
error[E0425]: cannot find function `select_write_back_target` in crate `bookie`  (×5 — tests/writeback_select.rs:153,187,217,251,283)
error[E0425]: cannot find function `write_back_count` in module `models`          (×4 — tests/writeback_select.rs:157,221,261,287)
error: could not compile `bookie` (test "writeback_select") due to 9 previous errors
```

### GREEN evidence

```
running 7 tests
test absent_section_defaults_to_none ... ok
test write_to_parses ... ok
test two_matches_disable_globally ... ok
test one_url_substring_match_flags_that_row ... ok
test zero_matches_disables_writeback ... ok
test write_to_naming_unknown_host_flags_nothing ... ok
test one_display_name_match_case_insensitive ... ok
test result: ok. 7 passed; 0 failed; 0 ignored
```

### What was added

**`src/db/models.rs`** (new 05-03 section after `write_back_calendars`, mirroring `excluded_by_list` :555 and `set_calendar_pointer` :934 precedents):

- `write_back_match(url, display_name: Option<&str>, needle) -> bool` — pure function; case-insensitive URL substring OR display_name equality; empty needle matches nothing (mirrors `excluded_by_list` semantics).
- `set_write_back(exec, calendar_id, flag) -> Result<()>` — executor-generic UPDATE of the `write_back` column (the only write the selection performs).
- `write_back_count(exec) -> Result<i64>` — executor-friendly COUNT of flagged rows; the seed-time gate 05-06 will read (PD-39 discipline).
- `reset_write_back_all(exec) -> Result<u64>` — clears the flag on every row; the global 0/>1 fail-safe guard.
- `all_calendars(pool) -> Result<Vec<(id, url, display_name)>>` — all-calendars fetch (mirrors `write_back_calendars` minus the flag filter) so selection is global across connections, not per-connection.

**`src/lib.rs`**:

- `pub async fn select_write_back_target(store, write_to: Option<&str>) -> db::Result<()>` — the boot selection helper: full reset first (fail-safe base; stale flags from a previous boot or a removed `[calendar]` section can never leak), then match over ALL persisted calendars rows, flag matches via `set_write_back`, then the global exactly-one guard: `write_back_count != 1` ⇒ `reset_write_back_all` + counts-only `tracing::warn!(matches = n, "write-back disabled: write_to matched {n} calendars (need exactly 1)")`. No URLs, no display names in the log line (TM-P5-07s / PD-42). `write_to = None` ⇒ disabled, silent (green-state default).
- Wired into `seed_calendars_from_config` AFTER the per-connection seeding loop (:103-111 chain), warn-and-continue: a selection failure logs and boot proceeds; the booking flow is never blocked (D-28).

### Tests (tests/writeback_select.rs, Task-2 group)

All five drive `select_write_back_target` over calendars rows seeded through the real config→DB chain (`seed_caldav_connections` → `seed_calendars_for_connection`), asserting persisted flag state (not log strings). No env layer touched ⇒ ENV_LOCK not needed.

- `one_url_substring_match_flags_that_row` — [Work-by-URL, Personal], write_to="work" ⇒ exactly the work row flagged (display_name "Office" deliberately non-matching, pinning the URL arm).
- `one_display_name_match_case_insensitive` — write_to="WORK" flags display_name "Work" (URL deliberately non-matching, pinning the name arm).
- `zero_matches_disables_writeback` — write_to="nowhere" ⇒ all rows 0, no panic.
- `two_matches_disable_globally` — two connections each with one matching calendar ⇒ ALL rows 0 (count is global, TM-P5-06s).
- `write_to_naming_unknown_host_flags_nothing` — write_to naming an undiscovered host ⇒ zero flags (TM-P5-02s: selector never invents hosts).

### Acceptance greps (all pass)

- `grep -rn "write_to" src/http/ src/booking/ src/email/ src/calendar/` → NOTHING (selector never reaches a request path).
- `write_to` appears in src only in `config.rs` + `lib.rs` (config + seeder only).
- `grep -n "reset_write_back_all\|write_back_count" src/lib.rs` → the global 0/>1 guard at :136,:150,:152.

### Full gate

- `cargo fmt --check` → clean (after `cargo fmt` normalized two new-code diffs).
- `cargo clippy --all-targets -- -D warnings` → clean, exit 0.
- `cargo test > /tmp/t05-03.log` → exit 0; aggregated: **308 passed, 0 failed, 0 ignored** across 30 test binaries.

## Files touched

- `src/config.rs` (Task 1), `config.example.toml` (Task 1), `tests/writeback_select.rs` (Task 1 + Task 2), `src/db/models.rs` (Task 2), `src/lib.rs` (Task 2). All staged explicitly; single atomic commit `8a57d1d`. Not pushed.

## Deviations

- None material. Two implementation notes within plan latitude ("executor's choice, behavior locked"):
  1. Selection runs over ALL persisted calendars rows (via `all_calendars`) rather than only rows "just seeded" — the plan explicitly allows re-SELECT and this makes the exactly-one rule correctly global across connections and restart-safe (every boot resets first, so a removed `[calendar]` section can't leave a stale flag).
  2. `write_to = None` resets all rows and returns silently (no warn) — the default state is not an anomaly worth a log line; the counts-only warn fires only when a selector is configured but matches 0 or >1.

## Notes for the orchestrator

Plan 05-03 is complete and committed (`8a57d1d`). The `write_back` flag substrate is now populated at boot: exactly one discovered calendar can carry `write_back = 1`, everything else is fail-safe disabled with a counts-only warn. 05-06 can read `models::write_back_count` / `models::write_back_calendars` at seed time per PD-39. The `select_write_back_target` helper is public and takes `Option<&str>`, so later plans can reuse or test it directly. No writer calls, outbox rows, or drain changes were made (those are 05-05/05-06 per the scope note). Baseline grew 301 → 308 with zero regressions; caldav_seeding.rs and all boot tests pass unchanged.