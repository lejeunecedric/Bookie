---
one_liner: "Phase e2e close-out: the write-back saga proven at the wire level against a wiremock CalDAV server through the real flows (book/reschedule/cancel, drain, reconcile) plus the security sweep."
requirements_completed: [CAL-04, CAL-05, CAL-06]
---

# Plan 05-08 SUMMARY — Phase E2E Close-Out: The Saga Proven at the Wire Level

**Status:** COMPLETE · **Requirements:** CAL-04, CAL-05, CAL-06 · **Gate:** cargo fmt --check OK · cargo clippy --all-targets -- -D warnings OK · cargo test exit 0 — 35 `test result` lines aggregated to **368 passed / 0 failed / 0 ignored** (baseline 359 + 9 new in tests/calendar_writeback_e2e.rs).

## Task 1 — happy paths at the wire level (commit 1c676e3)

`tests/calendar_writeback_e2e.rs` (new, only file touched — `tests/common/mod.rs` unchanged): one wiremock CalDAV server + one connection/calendar row with `write_back = 1` (allow_private = 1, distinctive fixture password) + the production router. The drain is driven through `DrainGate::try_drain` with the REAL `CaldavWriter` (tests/drain.rs precedent, controlled `now`, no sleeping). Four tests:

- `confirm_books_and_puts_vevent_with_inm_star` (criterion 1 / CAL-04): form booking → drain → recorded PUT carries `If-None-Match: *`, `text/calendar` content type, and a VEVENT with `UID:bookie-{id}@bookie`, `DTSTART;TZID=Europe/Paris` (no Z-suffixed DTSTART/DTEND), `ORGANIZER:mailto:host@example.test`, the escaped visitor ATTENDEE, DESCRIPTION with notes + jitsi video link; pointer stored verbatim from the response ETag; row 'done'.
- `reschedule_puts_with_verbatim_if_match` (criterion 2 / CAL-05): reschedule via token flow → recorded PUT carries `If-Match` exactly the stored etag and the NEW TZID times; pointer refreshed.
- `update_412_rereads_and_retries_once_at_the_wire` (criterion 2): stale-etag PUT → 412, re-read GET serves `ETag: "fresh"`, one retried PUT with `If-Match: "fresh"`; recorded call order PUT, GET, PUT (exactly, no third attempt); stored etag == `"fresh"` byte-for-byte.
- `cancel_deletes_with_if_match_and_clears_pointer`: DELETE with verbatim If-Match, pointer cleared, row 'done'; no-pointer leg: a booking that never wrote issues ZERO writer calls (honest no-op, row 'done').

Harness note: every PUT mount carries a distinguishing conditional-header matcher (If-None-Match vs If-Match <etag>), so legs can never shadow each other and the matcher itself pins the verbatim header value. Post-drain token actions use `emailed_link` (links from the confirmation email recorded by FakeTransport) because the confirmation drain rotates the page-issued token pair; after a reschedule the fresh cancel link comes from the reschedule success page (notices are link-free, PD-38).

## Task 2 — failure isolation, reconciliation, security sweep (commit 2a5c8b3)

Five tests, all GREEN on first run (existing production behavior from plans 05-05/05-07 pinned at the wire level — no RED observed, documented honestly):

- `failed_write_keeps_booking_confirmed_and_retries` (criterion 3 / CAL-06): create PUT → 500 with a PII-laden body → booking stays 'confirmed', visitor flow unaffected (303 + 200 confirm page before any calendar work), row 'pending' with next_retry_at = now + 60 s, last_error = 'server_error' (never the body); clock stepped through BACKOFF_SECS → attempts climb → dead at MAX_ATTEMPTS with a clean last_error; a healed mock is NOT re-attempted for the dead row (zero writer calls).
- `reconcile_detects_orphan_and_ghost_detection_only` (criterion 4 / CAL-06): PROPFIND lists `bookie-9@bookie.ics` (no live booking) + a pointer-less confirmed booking with no pending rows → exactly one orphan (booking_id NULL) + one ghost; ZERO PUT/DELETE/POST recorded (detection-only at the wire level); issue rows carry no attendee PII.
- `no_credential_leak_across_the_saga` (security req 1): full create → reschedule → cancel cycle — every recorded mutating request's Authorization header equals the expected Basic encoding exactly; a second booking driven to the dead-letter has a last_error with no password/'Basic' substring; no recorded request surface carries the raw password.
- `crafted_attendee_name_is_escaped_on_the_wire` (security req 3): name `Evil, Inc.;X-INJ:pwned` + CRLF notes → exactly ONE ATTENDEE line, name RFC-5545-escaped in CN, zero raw unescaped name, zero raw CRLF in property values, `X-INJ` appears only inside the escaped value.
- `stored_etag_roundtrips_byte_for_byte` (security req 4): odd etag `W/"v 1"` (W/ prefix, quotes, space) stored verbatim and replayed verbatim in If-Match on update (the mount matcher itself pins the value).

## RED/GREEN evidence

- Task 1 (carried-over state): the pre-fix run showed RED — 1 passed / 3 failed — caused by a HARNESS bug (stale page-issued token links after the confirmation drain rotates them), fixed by the `emailed_link` helper; then 4/4 green. No production bug was ever exposed.
- Task 2: 5/5 green on the first run — the saga/writer/reconcile seams already implement the specified behavior; the tests pin it at the HTTP boundary. No production source was modified at any point.

## Final gate

- `cargo fmt --check`: exit 0.
- `cargo clippy --all-targets -- -D warnings`: exit 0 (no warning in the new target).
- `cargo test`: exit 0; all 35 `test result` lines aggregated to **368 passed / 0 failed / 0 ignored**.
- Source checks: `grep -c "#\[ignore\]" tests/calendar_writeback_e2e.rs` == 0; no `ThreadSleep`/`tokio::time::sleep` in the file (controlled clock only).

## Commits

- `1c676e3` — `feat(05-08): e2e wire-level proof of the write-back saga happy paths` (Task 1, tests/calendar_writeback_e2e.rs only).
- `2a5c8b3` — `feat(05-08): e2e failure isolation, reconciliation and security sweep` (Task 2, same file).

## Files

- `tests/calendar_writeback_e2e.rs` (new, both tasks). No other file modified; `tests/common/mod.rs` untouched (no writer-injection helper was needed — the drain is driven directly with the real `CaldavWriter`).

## Deviations

- No harness changes to `tests/common/mod.rs`: the plan allowed additive helpers only if needed; driving `DrainGate::try_drain` with the real writer made them unnecessary.
- Task 2 tests were already green on first run (existing behavior); per the TDD instruction this is documented honestly rather than manufacturing a RED. No production bug was found, so nothing was stopped or reported as a defect.
- In `no_credential_leak_across_the_saga`, the post-reschedule cancel link is taken from the reschedule success page (`extract_link(&success, "Cancel")`) rather than `emailed_link`, because notices are link-free (PD-38) and the move rotates the token pair.
- No dependencies, web research, model changes, pushes, or `.planning` edits other than this requested SUMMARY (left uncommitted).

## Notes for the next executor

- The phase's wire-level proof is complete: criteria 1-4 and security reqs 1/3/4 are asserted on RECORDED REQUESTS through the real entry points. The phase-verify step may add a live Radicale proof per the DISCUSSION-LOG Gate-4 deferral (kept env-gated, out of the gate).
- Reconciliation auto-deletion of orphans remains Phase 6+ with dashboard confirmation; the issues table (`calendar_reconcile_issues`) is queryable as-is.
- This summary file is intentionally not committed.
