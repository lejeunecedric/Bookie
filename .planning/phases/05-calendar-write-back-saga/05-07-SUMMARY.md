---
one_liner: "Detection-only reconciliation (orphan/ghost) on the 60 s tick, counter-gated hourly and PROPFIND-only."
requirements_completed: [CAL-06]
---

# Plan 05-07 SUMMARY — Reconciliation: Orphan/Ghost Detection on the 60 s Tick (D-32)

**Status:** COMPLETE · **Requirements:** CAL-06 · **Gate:** cargo fmt --check OK · cargo clippy --all-targets -- -D warnings OK · cargo test 359 passed / 0 failed / 0 ignored (34 `test result` lines; baseline 349 + 10 new).

## Task 1 — models helpers + reconcile_once (commit e1a462a)

- `src/db/models.rs` gained three helpers: `upsert_reconcile_issue` (executor-generic; INSERT … ON CONFLICT (COALESCE(booking_id, 0), kind, uid) DO UPDATE refreshes created_at/detail — verified against SQLite's expression-index upsert), `delete_reconcile_issues` (full-refresh delete, returns count) and `reconcile_bookings_snapshot` ((id, status, calendar_href, has_pending_calendar_row) for non-cancelled bookings; the pending flag is an EXISTS over `calendar_%` outbox rows in ('pending','sending')).
- `src/calendar/reconcile.rs` (new, exported from `src/calendar/mod.rs`): `RECONCILE_EVERY_TICKS = 60` (PD-49), `ReconcileReport { orphans, ghosts }`, `reconcile_due(&AtomicU64, every)` (first fire at tick N, not tick 0), and `reconcile_once(pool, cfg, now)` — gated on `write_back_count == 1`, one Depth-1 PROPFIND of the write-back collection (`Method::from_bytes`, plain `Reader::from_str` bare-href matching, capped read, SSRF-pinned client, single-exposure Basic auth), orphan/ghost detection, and a full-refresh record (delete-all-then-upsert in ONE transaction). A PROPFIND failure deletes NOTHING (previous state preserved). The pass takes NO writer parameter — zero mutating CalDAV calls (grep-provable, TM-P5-08r); issue rows carry uid + kind + static detail class only (TM-P5-07r).
- `tests/calendar_reconcile.rs` (new, 10 tests): orphan/ghost detection, pending-row and cancelled-booking exclusions, resolve-on-next-pass, propfind-failure-preserves, detection-only proof (wiremock records PROPFIND only), disabled-write-back no-op (zero HTTP), PII-free issue rows, and the `counter_fires_every_n_ticks` unit test.

## Task 2 — tick counter-gate wiring (commit c890f83)

- `src/main.rs`: an `AtomicU64` local to the spawned tick loop; after the `try_drain` match block (independent of drain success, OUTSIDE DrainGate's lock), `reconcile_due(&counter, RECONCILE_EVERY_TICKS)` gates `reconcile_once(&pool, &cfg, now)` — `Ok` logs `tracing::info!(orphans, ghosts, "calendar reconcile pass")`, `Err` logs `tracing::warn!` (warn-and-continue, D-25; never panics the tick). Default config (write-back disabled) short-circuits before any HTTP — existing boot/tick tests pass unmodified.

## RED/GREEN evidence

- **Task 1 RED:** `error[E0432]: unresolved import bookie::calendar::reconcile`.
- **Task 1 GREEN:** `test result: ok. 10 passed; 0 failed; 0 ignored` for `calendar_reconcile`.
- **Task 2 GREEN:** same suite still 10 passed after the main.rs wiring; clippy clean.

## Final gate

- `cargo fmt -- --check`: exit 0.
- `cargo clippy --all-targets -- -D warnings`: exit 0.
- `cargo test`: exit 0; all 34 `test result` lines aggregated to **359 passed / 0 failed / 0 ignored**.
- Source checks: `Method::from_bytes` present in reconcile.rs; `Reader::from_str` ×2, no namespace-aware reader; `pub const RECONCILE_EVERY_TICKS: u64 = 60`; no `.delete(`/`.put(`/`.post(` calls in reconcile.rs; the counter-gated `reconcile_once` call in main.rs sits after the `try_drain` block with its `tracing::warn!` error branch.

## Commits

- `e1a462a` — `feat(05-07): detect calendar reconciliation issues` (Task 1).
- `c890f83` — `feat(05-07): counter-gate the reconcile pass on the 60 s tick` (Task 2, src/main.rs only).

## Files

- `src/calendar/reconcile.rs` (new), `src/calendar/mod.rs`, `src/db/models.rs`, `tests/calendar_reconcile.rs` (new) — Task 1.
- `src/main.rs` — Task 2.

## Deviations

- `upsert_reconcile_issue` and `delete_reconcile_issues` are executor-generic (not pool-only) so the full-refresh record runs inside one transaction — the plan allowed the executor's choice for the upsert; the same idiom as 05-06's outbox helpers.
- `reconcile_once` takes `cfg: &RuntimeConfig` per the plan signature but does not read it (credentials load from the write-back calendar's connection row, like the saga); the parameter is kept for signature stability with the drain-style call sites.
- The reconcile sweep's per-uid log line is `tracing::debug!` inside the module; the `tracing::info!` counts line lives at the tick call site per the Task-2 spec (no double info logging).
- One extra test beyond the eight named (`issue_rows_carry_no_attendee_pii`, TM-P5-07r) plus the Task-2 counter unit test.
- No dependencies, web research, model changes, pushes, or `.planning` edits other than this requested SUMMARY (left uncommitted).

## Notes for the next executor

- 05-08 (e2e) is next; the reconcile pass is detection-only — auto-deletion of orphans remains Phase 6+ with dashboard confirmation. The issues table (`calendar_reconcile_issues`, migration 0009) is queryable as-is for that surface.
- The summary file is intentionally not committed.
