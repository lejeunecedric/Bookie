---
phase: 04-email-durable-outbox
date: 2026-12-17
verdict: CHANGES_REQUESTED
critical: 0
high: 1
medium: 2
low: 2
---

# 04-REVIEW — Phase 4: Email & Durable Outbox

Reviewed surface: `git diff 2fce343..HEAD` (37 files, +6410/−89). Gate re-verified
independently: `cargo fmt --check` clean, `cargo clippy --all-targets -- -D warnings`
clean, `cargo test` aggregated **280 passed / 0 failed / 0 ignored**.

## Findings

| id | severity | file | summary |
|----|----------|------|---------|
| CR-01 | HIGH | src/email/drain.rs:116 (+ src/http/public.rs:1076) | Cancelled bookings still receive reminder emails (and .ics invites) |
| CR-02 | MEDIUM | src/booking/service.rs:436 | PD-36 re-timing has no future-fire-time guard — reschedule to a near slot fires a stale "24 hours" reminder instantly |
| CR-03 | MEDIUM | src/http/public.rs:1068 | Cancel token consumed outside the flip transaction — DB failure leaves a consumed token on a live booking |
| CR-04 | LOW | src/email/drain.rs:83 | Dead-threshold decision uses a pre-claim attempts snapshot; rare interleaving allows extra retries |
| CR-05 | LOW | migrations/0008_outbox_sending_status.sql:37 | Rebuild keeps `DEFAULT (datetime('now'))` (space separator) against the DATETIME_FMT lexicographic invariant |

## Detail

### CR-01 — HIGH — reminders fire for cancelled bookings

**What:** The cancel handler (`src/http/public.rs:1076-1091`) flips the booking to
`cancelled` and seeds the cancellation notice in one BEGIN IMMEDIATE — but leaves any
`pending` `reminder_24h` / `reminder_1h` rows untouched. The drain
(`render_for_send`, `src/email/drain.rs:116-163`) loads the booking via
`booking_row_by_id` with NO status filter and renders reminder kinds
unconditionally; nothing in `drain.rs`, `render.rs`, or `outbox.rs` ever reads
`booking.status` (grep: 0 hits for `booking.status` in the email layer).

**Why it matters:** A visitor who books a slot ≥25 h out and then cancels still
receives "Reminder: your 30 Minute Meeting starts in 24 hours" — plus a .ics invite —
hours or days later, directly contradicting the cancellation notice ("No further action
is needed"). This is the same false-alarm class TM-P4-20 records for RESCHEDULE
(handled via PD-36 re-timing); for CANCEL it is neither handled nor recorded as an
accepted limitation anywhere in the phase docs. User-visible incorrect email = bug /
spec violation (MAIL-02/MAIL-03 intent).

**Fix direction:** Retire pending reminder rows in the cancel handler's existing
transaction — add an executor-generic `outbox::cancel_pending_reminders(exec,
booking_id)` doing `UPDATE email_outbox SET status='dead',
last_error='booking cancelled' WHERE booking_id=? AND kind IN ('reminder_24h',
'reminder_1h') AND status='pending'` (dead, not deleted: visible, never re-selected).
Belt-and-braces: have `render_for_send` skip + dead-letter rows whose loaded booking
has `status='cancelled'` for non-notice kinds. Add an e2e test: book far slot → cancel
→ drain at a reminder fire instant → assert NO "Reminder" subject is sent.
(Note: the confirmation-then-cancellation ordering in `cancellation_notice_delivered`
is tested and intentional — this finding is about reminders firing much later.)

### CR-02 — MEDIUM — re-timing can make a reminder instantly due with wrong countdown

**What:** `retiming_pending_reminders` (`src/booking/service.rs:436-443`,
`src/db/outbox.rs:102-124`) sets `next_retry_at = new_start − 24h / − 1h` with no check
that the result is still in the future. Rescheduling to a slot less than 24 h away
(permitted — `min_notice_min` can be as low as 60) re-times `reminder_24h` to a PAST
instant → the next drain sends it immediately, with the hardcoded countdown text
"starts in 24 hours" (`render.rs:182-186`) while the meeting starts in, say, 3 hours.

**Why it matters:** PD-37 exists precisely to prevent "a stale '24h reminder' that
would fire instantly — reads as a bug to every operator"; the reschedule path
reintroduces exactly that. Misleading email content, not just timing.

**Fix direction:** Apply the PD-37 guard inside the re-timing UPDATE or at the call
site: only re-time a reminder kind when `new_start − offset > now`; otherwise leave the
row (it will fire on its original schedule, which is at worst late) or mark it dead with
a recorded class. Alternatively compute the countdown text from
`next_retry_at`/`utc_start` at render time instead of hardcoding "24 hours"/"1 hour".
Test: book far slot → reschedule to a slot <24 h out → drain → assert no reminder sent
(or sent with an honest countdown).

### CR-03 — MEDIUM — cancel token consumption is not atomic with the cancel

**What:** `cancel_booking` (`src/http/public.rs:1068`) runs
`tokens::verify_and_consume` on the pool (own transaction, committed), THEN performs
the flip+seed in a second BEGIN IMMEDIATE. If the flip transaction fails (DB error →
500), the token is already consumed but the booking stays active: the visitor's cancel
link is dead and nothing cancels the booking. Recovery exists only incidentally (the
confirmation page re-issues a pair on render, PD-27).

**Why it matters:** The reschedule path deliberately does in-transaction consumption
precisely so "a rejected or failed move rolls the consumption back" (TM-P4-04,
`tokens::verify_and_consume_in_tx`). The cancel path — edited in this same phase for
atomicity (04-07 Task 1) — kept the split, an inconsistency with a real (if narrow)
lost-update window. The 04-07 SUMMARY records "token semantics unchanged" but does not
record the consumed-but-not-cancelled failure mode.

**Fix direction:** Move consumption into the flip transaction: acquire → BEGIN
IMMEDIATE → consume-in-tx (the `verify_and_consume_in_tx` helper already exists) →
`models::cancel_booking` → seed notice → commit, so a failed flip rolls the consumption
back and the link stays retryable.

### CR-04 — LOW — stale attempts snapshot in the dead/retry decision

**What:** `drain_once` computes `attempt = row.attempts + 1` from the pre-claim
`due_rows` snapshot (`src/email/drain.rs:83`). In a rare interleaving — another pass
claims the row, fails, and re-times it to pending between our SELECT and our claim —
the in-memory value understates the true post-claim attempts, so the
`attempt >= MAX_ATTEMPTS` dead check can be off by one (an extra failed retry or two).
`mark_retry` re-reads attempts from the DB, so backoff offsets stay correct, and the
claim gate makes double-SEND impossible regardless.

**Why it matters:** Bounded, harmless-ish (attempts only count failures; a successful
send resolves to done), but the D-23 "dead after the 5th failed attempt" line can be
exceeded under contention.

**Fix direction:** Use the post-claim value: have `claim` return the new attempts
(`UPDATE ... RETURNING attempts` or a re-read like `mark_retry` does) and pass that
into `resolve_failure`.

### CR-05 — LOW — space-separated DEFAULT survives the 0008 rebuild

**What:** `migrations/0008_outbox_sending_status.sql:37` keeps
`next_retry_at TEXT NOT NULL DEFAULT (datetime('now'))` — SQLite's space-separated
format — while the entire store layer's invariant (documented in
`src/db/outbox.rs:5-9`) is DATETIME_FMT (`...THH:MM:SS`, 'T' separator) lexicographic
comparison. Any row inserted without an explicit `next_retry_at` (external tooling, a
future manual insert) would compare incorrectly against `due_rows`' bound values
(space < 'T', so it would look due far too early).

**Why it matters:** Latent trap only — every app writer binds `fmt(...)` explicitly —
and the 04-01 plan mandated "the EXACT 0003 column set", so this is spec-conformant.
Flagging so the inconsistency is a decision, not an oversight.

**Fix direction:** Follow-up migration changing the default to
`(strftime('%Y-%m-%dT%H:%M:%S','now'))`, or drop the DEFAULT so a missing
`next_retry_at` fails loudly instead of seeding a mis-sorted row.

## Verified SOLID

- MAIL-05 / ROADMAP criterion 4: `transport.send` is called ONLY in `drain.rs` (grep-verified); book/cancel/reschedule handlers write outbox rows only; `POST /api/cron/run` is the sanctioned drain trigger, not an inline send.
- D-22 claim-before-send: `claim` is an atomic `UPDATE ... WHERE status='pending'` that commits independently of any SMTP call; `rows_affected` is the whole verdict; `claim_race_single_send` + `claim_is_atomic_single_winner` prove exactly-once under contention.
- Boot orphan recovery: `recover_orphans` in `boot_open` runs BEFORE the first drain and dead-letters every stuck 'sending' row — a restart can never double-send; loss is visible via `last_error` + warn log.
- Migration 0008 follows the 0006 rebuild idiom exactly (`-- no-transaction`, FK off/on, own BEGIN/COMMIT, IF EXISTS guards), preserves all rows and the full 0003 column set, widens the CHECK correctly, recreates `ix_outbox_due`, adds the `ux_outbox_one_shot` partial unique index; `migration_version_count_is_eight` updated in-phase.
- CRON_SECRET handling: 503-when-unset checked BEFORE auth, bare 401 with empty body, hand-rolled constant-time compare with no early return on byte inequality, scheme case-insensitive; `cron_endpoint.rs` asserts all four response classes and that no body ever echoes the secret or the presented header.
- SecretString discipline extended to the new sections: Debug no-leak tests cover `[smtp]` password, `[[caldav]]` password, AND `[cron]` secret on both config shapes; `LettreTransport` has a manual Debug showing the sender only; no Clone on anything holding credentials.
- TransportError/RenderError Displays are static sanitized classes — the lettre error chain is classified and dropped; `transport_error_display_is_sanitized` asserts no credentials/addresses/body fragments.
- `last_error` PII chokepoint: every write funnels through `resolve_failure` → `sanitize_class` (200-char cap); inputs are static classes only; `dead_after_max_attempts` asserts no recipient data in the stored error.
- Template-override dir: only the four fixed kind filenames are ever read (`RenderKind::template_file`) — no user-controlled path component, no traversal; missing/unreadable warns (dir + kind only) and falls back to embedded; substitution is single-pass (no chaining) with HTML-escaped values; all three branches tested (shadow / fallback / unset).
- PD-38 single emission path: `classify_row` is the ONE rulebook shared by `verify_token`, `verify_and_consume`, `verify_and_consume_in_tx`; `issue_pair_in` shares the tombstone+insert logic; the drain builds links exclusively via `tokens::issue_pair` — no second classification or issuance site.
- Reschedule race safety: ONE BEGIN IMMEDIATE wraps token gate → self-excluding overlap re-check → status-guarded in-place move → notice seed → PD-36 re-timing → fresh token pair; UNIQUE violation maps to SlotTaken; `reschedule_post_racing_fresh_booking_loses`, double-POST Used-state, and cancelled-source tests all pass.
- Cancel flip + notice seed commit atomically in one BEGIN IMMEDIATE (04-07); PD-39 enable flags are enforced at the seed call sites (no zombie pending rows for disabled kinds).
- PD-36 re-timing UPDATE carries `status='pending'` — done/dead rows are never re-armed; `reschedule_notice_delivered_and_reminders_retimed` proves a fired reminder is not re-sent and a pending one is re-timed in place.
- DATETIME_FMT discipline: every outbox/token writer binds chrono-formatted strings; `due_rows`/`classify_row` comparisons are lexicographically exact within one format; the space-separator trap is documented at the store layer.
- Drain bounded + single-flight: DRAIN_LIMIT 50, oldest-due-first via `ix_outbox_due`, `DrainGate::try_lock` shared by the 60 s tick and the cron endpoint; `single_flight_no_stack` + `already_running_under_contention` prove passes never stack; the tick never panics (every outcome logged, loop continues).
- PII minimization: `EmailContext` is a whitelist — notes and additional-attendee emails never enter any body (`pii_exclusions` tests all kinds, html + text); logs carry booking id / kind / counts only; host Cc is ONE message (header, not a second row) so idempotency is untouched.
- Test quality: assertions are concrete (exact backoff offsets 60/300/900/3600, exact statuses, row counts, no-leak substrings); FakeTransport/GatedTransport seams avoid sleeping and live SMTP; `smtp_live` is env-gated with an honest skip and no fabricated credentials.
- Gate independently re-run at review time: fmt clean, clippy `-D warnings` clean, 280/0/0.
