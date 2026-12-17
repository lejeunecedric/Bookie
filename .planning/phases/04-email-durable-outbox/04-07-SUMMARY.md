---
one_liner: Cancellation and reschedule notices now seed atomically with their state changes (cancel flip, move + PD-36 reminder re-timing), notices carry the optional host Cc from one drain-side home, and the phase e2e suite proves ROADMAP criteria 1+2 end-to-end through the real router
requirements_completed:
  - MAIL-02
---

# 04-07 SUMMARY — Cancellation + Reschedule Notices, Host Copies, Phase E2E Close-Out

## What was built

**Task 1 — notice seeding (MAIL-02):**

- **`src/db/outbox.rs`** — new `retiming_pending_reminders(exec, booking_id, new_start_24h, new_start_1h) -> Result<u64>`: executor-generic PD-36 UPDATE (`next_retry_at = CASE kind WHEN reminder_24h THEN ? WHEN reminder_1h THEN ? END WHERE booking_id = ? AND kind IN (reminder_24h, reminder_1h) AND status = 'pending'`). One statement, so it rides the move's write lock and consumes the executor once. Returns rows re-timed for logging only. `done`/`dead` rows are never matched — a fired reminder is never re-armed or re-sent (TM-P4-20 recorded MVP limitation).
- **`src/booking/service.rs`** — `reschedule()` gains a 9th argument `email: &EmailSection` (the PD-39 gate is checked HERE, at the seeding call site — same boundary discipline as `book()`'s `OutboxSeedPolicy`). Inside the existing BEGIN IMMEDIATE move transaction, after `move_booking_in_place` succeeds: seed the `reschedule` row via `outbox::seed_notice` when `email.reschedule.enabled` (PD-39: disabled → NO row, no send, no Cc), then always run `retiming_pending_reminders` with `utc_start − 24 h / − 1 h`. Errors map through `RescheduleError::Booking(DbError.into())` — a seeding or re-timing failure rolls the whole move back (atomicity). Logs carry booking id + kind + retimed count only (TM-P4-13). The four unit-test call sites pass `&EmailSection::default()` (all kinds enabled).
- **`src/http/public.rs`** — the cancel handler's status flip and cancellation notice seed now commit in ONE BEGIN IMMEDIATE (previously `models::cancel_booking` ran pool-level, outside any transaction): acquire → BEGIN IMMEDIATE → `models::cancel_booking(&mut *tx, …)` → `outbox::seed_notice(&mut *tx, …, "cancellation", now)` when `state.cfg.email.cancellation.enabled` (PD-39) → commit. A committed cancel ALWAYS has its notice row; a failed cancel NEVER does (TM-P4-11 atomicity applied to cancel). Token semantics unchanged — `verify_and_consume` still runs first in its own transaction; the notice seed is inside the flip's transaction, per the plan's handler-side wrap option.
- **PD-41 host Cc — ONE home: `src/email/drain.rs` `render_for_send`.** After `render_email` (which deliberately leaves `cc` None — 04-05 seam), notice kinds (`RenderKind::Cancellation | RenderKind::Reschedule`) get `msg.cc = cfg.host.notify_email.clone()`. ONE message per notice: the Cc is a header, not a second outbox row, so idempotency is untouched. Unset → `cc` stays None → visitor-only, never an error (D-24). Confirmation and reminders stay visitor-only. The plan's files_modified did not list drain.rs, but the plan BODY explicitly directs this: "if the Cc fill is in the drain's ctx builder rather than the handler, edit that seam here (small, additive)" — recorded as the sanctioned exception.
- **`src/email/render.rs`** — doc comment only: the stale "PD-41 is 04-07's wiring — this seam leaves it None" note now points at the drain's send path as the Cc's home. No behavior change.

**Task 2 — phase e2e close-out (`tests/notifications.rs`, new, 6 tests):** all drive the REAL router (`router_with_mail`) + `drain_once` at the fixed clock with FakeTransport — no live SMTP, no sleeping. File-level doc comment records the TM-P4-21 accepted residual (email scanners/prefetchers may consume the single-use GET cancel/reschedule tokens once links are emailed; bounded by single-use + booking-scoped + meeting-start expiry + per-IP rate limiter; a false cancel is visible and the slot frees; POST-based hardening recorded as future work).

## Tests added (all in tests/notifications.rs)

| Test | Proves |
|------|--------|
| `cancellation_notice_delivered` | cancel via tokenized link seeds + drains: To = visitor, Cc None when unset (D-24), html+text reference the event and the cancellation, no `?t=` links, no attachment (PD-38), row lands `done` with `sent_at` |
| `cancellation_notice_cc_host` | with `notify_email` set: ONE message (visitor To, host Cc), still ONE row / ONE send — idempotency untouched (PD-41/D-24) |
| `reschedule_notice_delivered_and_reminders_retimed` | move seeds the notice AND re-times the PENDING reminder in place to new start − 1 h (PD-36); a `done` reminder is never re-armed and never re-sent (TM-P4-20); notice shows the new time, link-free and attachment-free |
| `reschedule_then_double_post_no_second_notice` | the 04-02 Used-state double POST seeds NOTHING — exactly one notice row and one delivered notice |
| `disabled_kinds_no_delivery` | PD-39 seed-time enforcement: cancellation/reschedule `enabled = false` → NO row and NO send, while the move still re-times pending reminders (re-timing is move hygiene, not a seed) |
| `confirmation_e2e_phase_close` | ROADMAP criterion 1 headline: book → drain → confirmation with .ics attachment (BEGIN:VCALENDAR) AND live base_url-prefixed `?t=` links; the emailed cancel link is then driven through the real router and cancels |

## RED/GREEN evidence (TDD contract)

**RED** — tests written first, run against the unmodified source (`cargo test --test notifications`): 5 failed, 1 passed. Failure list with the observed assertion output:

- `cancellation_notice_delivered` — `assertion left == right failed: confirmation + cancellation notice, left: 1, right: 2` (no cancellation row existed, drain sent only the confirmation)
- `cancellation_notice_cc_host` — failed (same root cause: no notice row/send)
- `reschedule_notice_delivered_and_reminders_retimed` — failed (no reschedule row; reminder never re-timed)
- `reschedule_then_double_post_no_second_notice` — `left: 1, right: 2` (no notice seeded by the move)
- `disabled_kinds_no_delivery` — `left: "2026-12-10T08:00:00", right: "2026-12-14T12:00:00"` (the PD-36 re-timing UPDATE did not exist yet)
- `confirmation_e2e_phase_close` — PASSED at RED: criterion 1 was already satisfied by the 04-06 drain + 04-05 render seam; this test is the phase-close proof/regression lock, not new-behavior coverage. Recorded, not silently debugged.

**GREEN** — after the Task 1 implementation: `cargo test --test notifications` → 6 passed / 0 failed. Targeted regressions all green unmodified: self_service 18, race_proof 2, walking_skeleton 12, outbox_store 6, outbox_seeding 5, email_render 8, drain 6, cron_endpoint 6, caldav_seeding 11, rate_limit 5, lib 76.

## Gate

- `cargo fmt --check` — clean
- `cargo clippy --all-targets -- -D warnings` — clean
- `cargo test` aggregated — **280 passed / 0 failed / 0 ignored** (baseline 274 + 6 new)

## Commits

- `f234d57` feat(04-07): notice seeding — atomic cancel flip+seed, reschedule seed + PD-36 reminder re-timing, PD-41 host Cc (Task 1; src files)
- `96b9d5b` feat(04-07): phase e2e close-out — notifications suite proves ROADMAP criteria 1+2 (Task 2; tests/notifications.rs)

## Deviations

- **src/email/drain.rs and src/email/render.rs touched beyond the plan's files_modified frontmatter.** Sanctioned by the plan body: the PD-41 Cc fill had to live at the drain's send seam ("if the Cc fill is in the drain's ctx builder rather than the handler, edit that seam here (small, additive)"). drain.rs change is 6 lines of behavior (the `matches!` Cc fill); render.rs change is a doc comment only. `grep -rn "notify_email" src/` shows exactly one wiring home: drain.rs (plus the config field definition).
- **PD-39 gate scope interpretation.** The must-haves sentence "both are gated by their respective enable flags (PD-39)" is read as "the two notice KINDS (cancellation, reschedule), each gated by its own flag at its seeding call site" — consistent with the plan's action text, which gates only the seeding ("seed the reschedule row (gated by [email.reschedule] enabled) AND run the PD-36 UPDATE" — no gate on the UPDATE) and with the PD-39 planner decision block (names only the two notice flags). The PD-36 re-timing UPDATE is deliberately NOT gated: it is move hygiene, not a seed — a committed move must never leave pending reminders pointing at the old slot (TM-P4-20). The `disabled_kinds_no_delivery` test asserts re-timing still happens while the notice is disabled, so both readings of the flag (reminder flag enabled in that test) keep the test valid.
- No pre-existing test failures were encountered; nothing to record on that front. No migrations added. No .planning/ files touched except this SUMMARY.

## Decisions

- **PD-36 reminder re-timing mechanics:** one executor-generic UPDATE (`retiming_pending_reminders`) using a CASE-on-kind expression, so both reminder kinds re-time in a single statement that consumes the executor once (sqlx Executor is by-value; two UPDATEs would need two executor arguments or a concrete connection type). UPDATE-not-reseed preserves `attempts` history and cannot collide with `ux_outbox_one_shot` (a reseed would). The WHERE carries `status = 'pending'`, so done/dead rows are structurally untouched. Called inside the move's BEGIN IMMEDIATE after `move_booking_in_place` returns `moved == true`; a failure rolls the move back. New-start offsets are computed from the SAME `utc_start` the move wrote (`utc_start − chrono::Duration::hours(24 / 1)`), formatted through the module's single `fmt()` so the DATETIME_FMT lexicographic invariant holds.
- **PD-41 Cc wiring:** filled in `drain.rs::render_for_send` — the send site — not in the renderer (04-05 kept `render_email` cc-None on purpose) and not at seed time (the outbox schema has no cc column and no migration was allowed; the Cc is a per-send header resolved from CURRENT config at drain time, which also means a config change between seed and send takes effect — recipients resolve from the current booking row at drain time per TM-P4-19, same discipline). Kind-gated via `matches!(kind, Cancellation | Reschedule)`; `cfg.host.notify_email.clone()` is None when unset, so "unset → visitor-only, never an error" falls out without a branch.
- **Cancel atomicity shape:** handler-side BEGIN IMMEDIATE wrap (the plan's first option) rather than an executor-generic cancel variant — `models::cancel_booking` was already executor-generic, so the handler could pass `&mut *tx` with zero store-layer changes. The seed is unconditional-within-the-transaction when the flag is enabled (the flip's status guard means an already-cancelled booking would be a no-op flip; seeding regardless keeps the invariant "a committed cancel ALWAYS has a notice row" and matches D-21's repeatable-per-booking design; the single-use token arbiter makes a second cancel unreachable in practice).
- **`reschedule()` takes `&EmailSection` rather than a bool:** avoids a boolean-trap argument at a 9-argument call site, keeps the PD-39 check inside the service (the acceptance grep for the flag checks at the seeding call sites hits both files), and mirrors the existing `EmailSection` dependency already imported by the module.

## Lessons

- The confirmation-page token pair is re-issued (and the old pair tombstoned) by `build_context` on every drain render — so e2e tests must drive cancel/reschedule POSTs/GETs with a page-issued token BEFORE any drain runs, or re-fetch the confirmation page to get a live pair. All six tests order the flow accordingly (cancel/reschedule first, drain after).
- The inline lint tool's E0670/let-chain errors are noise (it does not see edition 2024); cargo remained the source of truth throughout, as the environment gotchas predicted.
- `cargo fmt` reformats test files that are not yet tracked — run it before the first `git add`, not after.

## Notes for the phase verifier

ROADMAP Phase-4 success criterion 1 — a booking produces a confirmation email with the calendar attachment and working self-service links. Prove it by running cargo test --test notifications confirmation_e2e_phase_close. The test books through the real router, drains once with FakeTransport, and asserts the delivered message carries a booking.ics attachment whose bytes start with BEGIN:VCALENDAR, plus absolute base_url-prefixed reschedule and cancel links with ?t= token parameters; it then extracts the emailed cancel link and drives it through the real router, asserting the cancelled page renders — the emailed token is live end-to-end.

ROADMAP Phase-4 success criterion 2 — a cancelled or rescheduled booking notifies the attendee and the host. Prove it with cargo test --test notifications, which runs all six tests: cancellation_notice_delivered (visitor-only delivery, link-free, attachment-free, row done), cancellation_notice_cc_host (host Cc when notify_email is set, still one message and one row), reschedule_notice_delivered_and_reminders_retimed (the move re-times the pending reminder in place to the new start minus one hour and never re-arms a fired reminder), reschedule_then_double_post_no_second_notice (the rejected second POST seeds nothing), and disabled_kinds_no_delivery (a disabled kind produces no row and no send at seed time).

Atomicity and gate checks you can run directly: cargo test --test self_service and cargo test --test race_proof and cargo test --test walking_skeleton must pass unmodified (they did). The PD-39 flag checks live at the seeding call sites: grep for enabled in src/http/public.rs shows the cancellation flag gate in the cancel handler, and grep for reschedule.enabled in src/booking/service.rs shows the reschedule flag gate inside the move transaction. The PD-41 Cc has exactly one home: grep for notify_email in src shows the wiring in src/email/drain.rs render_for_send and the config field definition only.

Full gate at the phase tip: cargo fmt --check clean, cargo clippy --all-targets -- -D warnings clean, cargo test aggregated gives 280 passed, 0 failed, 0 ignored. The TM-P4-21 accepted residual (prefetchers may consume single-use GET tokens once links are emailed) is recorded in the tests/notifications.rs header doc comment and in the plan's threat model — it is a recorded acceptance, not an open defect.