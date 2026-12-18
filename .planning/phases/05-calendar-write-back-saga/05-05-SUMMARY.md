---
one_liner: "Execute calendar write-back rows through the drained outbox with conditional CalDAV writes and shared retry/dead-letter semantics."
requirements_completed: [CAL-04, CAL-05, CAL-06]
---

# Plan 05-05 SUMMARY — Drain Kind-Dispatch + Calendar Saga Execution

**Status:** COMPLETE · **Requirements:** CAL-04, CAL-05, CAL-06 · **Gate:** cargo fmt OK · cargo clippy --all-targets -- -D warnings OK · cargo test 340 passed / 0 failed / 0 ignored (32 `test result` lines).

## Task 1 — saga executor

- Added `src/calendar/saga.rs` and exported it from `src/calendar/mod.rs`.
- `execute_calendar_row` loads the selected write-back calendar and its connection credentials, loads the booking/event, builds the VEVENT with `build_writeback_vevent`, and dispatches `calendar_create`, `calendar_update`, and `calendar_delete`.
- Implemented INM:* create conflict fall-through, verbatim If-Match updates, one 412 re-read plus one in-pass retry, 404 re-create on update, idempotent 404 delete, pointer persistence/clearing, and static sanitized failure classes.
- The module never writes `bookings.status`; only the calendar pointer columns are updated.
- `NoopWriter`’s `write-back disabled` class is normalized to `calendar write-back disabled` so disabled write-back resolves honestly through the normal retry/dead-letter path.

## Task 2 — drain routing and writer threading

- `drain_once` now accepts `writer: &dyn CalendarWriter`; after the existing claim, kinds starting with `calendar_` execute the saga. Email rendering/sending remains on the existing path.
- `DrainedReport` gained additive `calendar_done` and `calendar_failed` counters.
- `DrainGate::try_drain`, `AppState.calendar_writer`, the cron endpoint, and the main tick thread the writer through. Production constructs `CaldavWriter` once, or `NoopWriter` for calendar-less installs.
- Updated all existing drain/cron/AppState call sites with `NoopWriter`; no existing test assertions were changed.
- Added the ten requested drain-level tests plus a focused NoopWriter disabled-class test. `tests/calendar_drain.rs` now has 22 passing tests (11 saga-direct and 11 drain-level).

## RED/GREEN evidence

- **Task 1 RED:** `error[E0432]: unresolved import bookie::calendar::saga`; `could not compile bookie (test \"calendar_drain\") due to 1 previous error`.
- **Task 1 GREEN:** `test result: ok. 11 passed; 0 failed; 0 ignored`.
- **Task 2 GREEN:** `test result: ok. 22 passed; 0 failed; 0 ignored` for `calendar_drain`; existing drain, notifications, cron endpoint, and walking-skeleton suites also passed after call-site updates.
- An async create/update recursion initially produced `error[E0733]: recursion in an async fn requires boxing`; the cross-path calls are boxed with `Box::pin`, with no behavioral change.

## Final gate

- `cargo fmt`: exit 0.
- `cargo clippy --all-targets -- -D warnings`: exit 0.
- `cargo test`: exit 0; all 32 `test result` lines aggregated to **340 passed / 0 failed / 0 ignored**.
- Source checks: `pub mod saga` present; `starts_with(\"calendar_\")` occurs after `outbox::claim`; no `UPDATE bookings` statement exists in `src/calendar/saga.rs`.

## Commits

- `91c2eaf` — `feat(05-05): execute calendar write-back saga` (Task 1).
- `7a77ecc` — `feat(05-05): route calendar rows through drain writer` (Task 2, including final formatting and NoopWriter normalization).

## Files

- `src/calendar/saga.rs`, `src/calendar/mod.rs`
- `src/email/drain.rs`, `src/http/mod.rs`, `src/http/cron.rs`, `src/main.rs`
- `tests/calendar_drain.rs`, `tests/common/mod.rs`, `tests/drain.rs`, `tests/notifications.rs`, `tests/cron_endpoint.rs`, `tests/walking_skeleton.rs`

## Deviations

- `cargo fmt` normalized formatting in `src/calendar/saga.rs`; that formatting is included in the Task 2 commit.
- One additional NoopWriter normalization test was added beyond the ten named Task 2 tests to prove the disabled-class contract.
- No dependencies, web research, model changes, pushes, or `.planning` edits other than this requested SUMMARY.

## Notes for the next executor

- Seeding call sites for booking/reschedule/cancel remain scoped to 05-06; reconciliation remains 05-07.
- The summary file is intentionally not committed.
