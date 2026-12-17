---
phase: 04-email-durable-outbox
date: 2026-12-17
status: all_fixed
fixed: [CR-01, CR-02, CR-03]
commits:
  - "7e63b8d fix(04): close review gaps CR-01/CR-02/CR-03 — retire reminders on cancel, guard reschedule re-timing, consume cancel token in-tx"
tests_before: 280
tests_after: 283
---

# 04-REVIEW fix report — CR-01 / CR-02 / CR-03

Gate at finish (all green): `cargo fmt --check` clean; `cargo clippy --all-targets -- -D warnings`
clean; `cargo test` aggregated **283 passed / 0 failed / 0 ignored** (baseline 280 + 3 new
regression tests). One atomic commit: `7e63b8d` (src/db/outbox.rs, src/booking/service.rs,
src/http/public.rs, tests/notifications.rs). CR-04 / CR-05 (accepted LOW residuals) untouched;
no migrations; verified paths (claim-before-send, D-22 orphan recovery, cron matrix, PD-38,
PII whitelist) unmodified.

TDD contract: each regression test was written FIRST and observed RED against the unfixed
code, then the fix was implemented to GREEN. Exact RED outputs recorded per finding below.

---

## CR-01 (HIGH) — Cancelled bookings still receive reminder emails

**Finding (verbatim):** "Cancelled bookings still receive reminder emails (and .ics invites) —
the cancel handler flips status and seeds the cancellation notice atomically but never retires
the booking's pending reminder_24h/reminder_1h rows, and the drain loads bookings with no
status filter and renders reminder kinds unconditionally."

**Fix applied:** New executor-generic `outbox::cancel_pending_reminders(exec, booking_id)` in
`src/db/outbox.rs` (follows the `mark_dead` / `recover_orphans` precedent): one UPDATE flips
pending `reminder_24h`/`reminder_1h` rows of the booking to `status='dead'` with the STATIC
class string `'booking cancelled'` written as a SQL literal — no interpolation, no PII, and
`sanitize_class` in `src/email/drain.rs` remains the only writer path for drain-side
`last_error` (the drain never touches these rows: `due_rows` selects `status='pending'` only).
The call sits INSIDE the cancel handler's existing BEGIN IMMEDIATE, between the status flip
and the notice seed (`src/http/public.rs`), so retirement is atomic with the cancel. Dead rows
are visible, never deleted (D-23 discipline). The review's optional belt-and-braces
drain-side status filter was NOT added — scope discipline: the task's sanctioned fix direction
is the outbox function + in-tx call, and dead rows can never be re-selected by the drain.

**Test added:** `cancel_retires_pending_reminders` (tests/notifications.rs) — books a far
slot (2026-12-09T10:00 Paris), cancels via the tokenized link, asserts BOTH reminder rows are
`dead` with `last_error='booking cancelled'`, then drains at 2026-12-09T08:30Z (an instant
where both reminders would be due) and asserts exactly 2 sends (confirmation + cancellation)
with NO subject starting with "Reminder".

**RED evidence (pre-fix run, exit 101):**

```
test cancel_retires_pending_reminders ... FAILED
panicked at tests/notifications.rs:495:9:
assertion `left == right` failed: reminder_24h retired on cancel (CR-01)
  left: "pending"
 right: "dead"
```

**GREEN evidence (post-fix):** `cargo test --test notifications` → 9 passed / 0 failed,
including `cancel_retires_pending_reminders ... ok`; full suite 283/0/0.

---

## CR-02 (MEDIUM) — PD-36 re-timing has no future-fire-time guard

**Finding (verbatim):** "Re-timing sets next_retry_at = new_start − 24h/−1h with NO
future-fire-time guard. Rescheduling to a slot <24h away makes reminder_24h instantly due,
and the drain sends it with the hardcoded 'starts in 24 hours' countdown while the meeting
starts in ~3h — reintroducing exactly the stale-reminder bug PD-37 prevents at seed time."

**Fix direction chosen: GUARD + RETIRE** (the sanctioned preference), for consistency with
PD-37's seed-time invariant and CR-01's retirement mechanism — the render-time countdown
variant would still leave a reminder firing at a nonsensical instant and would touch the
template layer; the guard keeps the fix entirely in the store layer and makes the stale row
visibly dead instead of silently wrong.

**Fix applied:** `outbox::retiming_pending_reminders` (src/db/outbox.rs) gained a `now`
parameter and a guard: the re-timing UPDATE now re-arms a pending reminder ONLY while its NEW
fire time is strictly in the future (`new fire > now`, lexicographic compare on the single
DATETIME_FMT), and in the SAME statement dead-letters rows whose new fire time is already
past with `status='dead'`, `last_error='reminder stale after reschedule'` (static class).
Implementation note: it is ONE UPDATE with CASE expressions, not two statements — sqlx 0.9's
`Executor::execute` move-consumes the executor and there is no blanket `&mut E` impl, so two
executions cannot share one generic `exec` parameter; the single statement also keeps the
operation trivially atomic inside the move transaction. Call site `service::reschedule`
(src/booking/service.rs) passes `now` and logs the touched count; `done`/`dead` rows and
notice kinds are never touched (TM-P4-20 semantics preserved).

**Test added:** `reschedule_near_slot_retires_stale_reminder` (tests/notifications.rs) —
books a far slot (2026-12-09T10:00 Paris), reschedules to TODAY 15:00 Paris (~6 h out;
min_notice_min is 0 in the test config), asserts reminder_24h is `dead` with class
'reminder stale after reschedule' and reminder_1h is still `pending` re-timed to
2026-12-07T13:00:00; drains at the fixed now → exactly 2 sends (confirmation + reschedule
notice), NO "Reminder" subject; then drains at 13:30Z → the re-timed 1 h reminder fires
exactly once with its honest countdown. The existing ≥24 h re-timing test
(`reschedule_notice_delivered_and_reminders_retimed`) and `disabled_kinds_no_delivery` stay
green unchanged.

**RED evidence (pre-fix run, exit 101):**

```
test reschedule_near_slot_retires_stale_reminder ... FAILED
panicked at tests/notifications.rs:546:5:
assertion `left == right` failed: stale reminder_24h dead-lettered, never fires late (CR-02)
  left: "pending"
 right: "dead"
```

**GREEN evidence (post-fix):** `reschedule_near_slot_retires_stale_reminder ... ok`;
`reschedule_notice_delivered_and_reminders_retimed ... ok` and
`disabled_kinds_no_delivery ... ok` (the ≥24 h re-timing path still re-times correctly);
full notifications suite 9/9, full gate 283/0/0.

---

## CR-03 (MEDIUM) — Cancel token consumed outside the flip transaction

**Finding (verbatim):** "The cancel token is consumed on the pool (own committed transaction)
BEFORE the flip+seed BEGIN IMMEDIATE. If the flip transaction fails, the token is burned
while the booking stays active and the visitor's cancel link is dead."

**Fix applied:** The cancel handler (src/http/public.rs) now mirrors the reschedule path's
TM-P4-04 structure: acquire → BEGIN IMMEDIATE → `tokens::verify_and_consume_in_tx` →
`models::cancel_booking` → `outbox::cancel_pending_reminders` (CR-01) → seed notice (PD-39
gated) → commit, ALL in the ONE transaction that consumes the token. Rejection/NotFound arms
simply drop the transaction (rollback; nothing was consumed on those paths anyway). A failed
flip now rolls the consumption back, so the link stays retryable.

**Test added:** `failed_cancel_keeps_token_retryable` (tests/notifications.rs). Flip failure
IS injected for real: a test-local SQLite trigger (`CREATE TRIGGER ... BEFORE UPDATE ON
bookings BEGIN SELECT RAISE(ABORT, ...) END`, dropped again before the retry leg — test-only
fault injection, no production or schema change) aborts the status flip. The test asserts:
the cancel GET returns 500; the cancel token's `used_at` is still NULL (not burned); the
booking status is NOT 'cancelled'; and after dropping the trigger the SAME link cancels
successfully (200 + cancelled page).

**Honest scope of what the test proves:** it proves consumption is transactional with the
flip — the rollback path (failed tx ⇒ token valid ⇒ link retryable) end-to-end through the
real handler. It does NOT simulate a crash between commit and response, and the single-use
Used-state on SUCCESS is covered by the pre-existing self_service replay test
(`cancel flow → replay → "already been used"`), which stays green.

**RED evidence (pre-fix run, exit 101):**

```
test failed_cancel_keeps_token_retryable ... FAILED
panicked at tests/notifications.rs:636:5:
a failed cancel must not consume the token (CR-03)
```

(i.e. the pre-fix handler consumed the token on the pool BEFORE the flip, so after the
injected 500 the token was already burned — exactly the reported bug.)

**GREEN evidence (post-fix):** `failed_cancel_keeps_token_retryable ... ok`; the existing
cancel flows (`cancellation_notice_delivered`, `cancellation_notice_cc_host`, self_service
cancel + replay/used-state tests) all stay green; full gate 283/0/0.

---

## Files changed (commit 7e63b8d)

- `src/db/outbox.rs` — new `cancel_pending_reminders`; `retiming_pending_reminders` gains the
  `now` guard + stale retirement (one CASE-driven UPDATE).
- `src/booking/service.rs` — reschedule call site passes `now`, logs the touched count.
- `src/http/public.rs` — cancel handler: single BEGIN IMMEDIATE wrapping token consume-in-tx +
  flip + reminder retirement + notice seed; doc comment updated.
- `tests/notifications.rs` — 3 regression tests (+`chrono::TimeZone`/`sqlx::Row` imports).

## Gate results

| Check | Result |
|---|---|
| cargo fmt --check | clean |
| cargo clippy --all-targets -- -D warnings | clean |
| cargo test (aggregated) | 283 passed / 0 failed / 0 ignored (27 result lines) |
| Baseline comparison | 280 → 283 (+3 new tests, 0 regressions) |