---
phase: 05-calendar-write-back-saga
date: 2026-12-18
status: passed
score: "4/4 ROADMAP criteria verified by execution against wiremock; review findings resolved; full gate 375/0/0 at e11660e; optional live Radicale proof absent"
verified_truths: 4
total_truths: 4
head: e11660e
resolution_head: e11660e
verifier: independent execution verifier plus orchestrator full-gate re-run; source read-only by verifier; report committed by orchestrator
---

# Phase 5 Verification — Calendar Write-Back Saga

**Verified:** 2026-12-18 at HEAD `e11660e` after resolution of review findings CR-01 through CR-04.
**Method:** PROVE BY EXECUTION. The five targeted suites were run independently with output redirected to
`/home/c/.hermes/profiles/devo/cache/scratch/bookie-phase5-verifier/`. Source assertions were inspected with
`grep` plus 60–120-line windows only. No source file was modified and nothing was committed.

**Scope note:** the planned proof surface is wiremock (`05-08-PLAN.md` line 51: live-credential tests are not in
the plan; the phase-verify step may add live Radicale separately). No live Radicale instance was available during
this verification (`127.0.0.1:5232` connection refused; `radicale` binary not installed). No live-Radicale result
is claimed. This is reported as a residual verification gap, not as a failure of the four ROADMAP criteria, whose
wire-level proofs all passed; the optional live-Radicale run remains unavailable.

**Resolution update — 2026-12-18:** review findings CR-01, CR-02 and CR-04 were fixed in commit `e11660e`
(`fix(05): close calendar write-back races`). CR-03 was already fixed in commit `5d15d9c`. The full orchestrator
gate was then run at `e11660e`: `cargo fmt --check` exit 0, `cargo clippy --all-targets -- -D warnings` exit 0,
and `cargo test` exit 0 with **375 passed / 0 failed / 0 ignored** across 35 test-result lines. The review is
therefore resolved; the only remaining verification residual is the optional live-Radicale proof. The Phase-6
dashboard surface remains explicitly out of scope.

## Execution results

| Suite | Command | Exit | Exact result line |
|---|---|---:|---|
| E2E | `cargo test --test calendar_writeback_e2e` | 0 | `test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s` |
| Drain | `cargo test --test calendar_drain` | 0 | `test result: ok. 22 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s` |
| Seeding | `cargo test --test calendar_seeding` | 0 | `test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s` |
| Reconcile | `cargo test --test calendar_reconcile` | 0 | `test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.06s` |
| Writer | `cargo test --test caldav_writer` | 0 | `test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.04s` |

Aggregate across these five suites: **64 passed / 0 failed / 0 ignored**. Full logs are in the scratch directory
named above. The orchestrator's full-gate claim (368 passed) was supplied as context and was not re-run here.

## Proof table by ROADMAP criterion

| # | Criterion | Execution evidence | Source assertions inspected | Verdict |
|---|---|---|---|---|
| 1 | Confirmed booking creates a VEVENT in the selected CalDAV calendar with TZID times, organizer, attendees, video link and description | `cargo test --test calendar_writeback_e2e` → `confirm_books_and_puts_vevent_with_inm_star ... ok` (exit 0); `book_seeds_calendar_create_atomically ... ok` in `calendar_seeding` (exit 0) | `tests/calendar_writeback_e2e.rs:317-396`: real form booking + real drain; recorded PUT asserts `If-None-Match: *`, `UID:bookie-{id}@bookie`, `DTSTART;TZID=Europe/Paris`, no Z-suffixed DTSTART/DTEND, `ORGANIZER:mailto:host@example.test`, escaped `ATTENDEE`, `DESCRIPTION` containing notes and `Video: https://meet.jit.si/...`; pointer and outbox row asserted | **VERIFIED** (wiremock) |
| 2 | Reschedule/cancel update or delete with verbatim href/etag; `If-None-Match:*` create, `If-Match` update/delete, 412 → re-read + one retry | Same E2E suite → `reschedule_puts_with_verbatim_if_match ... ok`, `cancel_deletes_with_if_match_and_clears_pointer ... ok`, `update_412_rereads_and_retries_once_at_the_wire ... ok`, `stored_etag_roundtrips_byte_for_byte ... ok`; writer suite → `create_sends_inm_star_and_captures_etag_verbatim ... ok`, `update_sends_stored_etag_byte_for_byte ... ok`, `delete_with_etag_sends_if_match ... ok` (all exit 0) | `tests/calendar_writeback_e2e.rs:398-444` (verbatim `If-Match: W/"v1"`, new TZID times, refreshed pointer); `:446-500` (recorded order exactly `PUT, GET, PUT`, retry `If-Match: "fresh"`, no third attempt); `:502-530` (conditional DELETE); `tests/caldav_writer.rs:35-82,131-183` | **VERIFIED** (wiremock) |
| 3 | CalDAV failure keeps booking confirmed; durable retry with backoff; visible sanitized `last_error` | E2E suite → `failed_write_keeps_booking_confirmed_and_retries ... ok`; drain suite → `failed_write_never_touches_booking_status ... ok`, `saga_failed_write_is_retry_with_sanitized_class ... ok` (exit 0) | `tests/calendar_writeback_e2e.rs:577-670`: PUT 500 with PII/credential-laden body; booking remains `confirmed`; row `pending`, `next_retry_at = now+60s`, `last_error = "server_error"`; attempts climb on `BACKOFF_SECS`; dead at `MAX_ATTEMPTS`; healed mock is not retried; no PII/credential in `last_error`. `tests/calendar_drain.rs:798-828` repeats the status invariant through the drain | **VERIFIED** (wiremock + fake writer) |
| 4 | Reconciliation detects orphan events by `bookie-` prefix | Reconcile suite → `orphan_detected_when_booking_gone ... ok`, `ghost_detected_when_write_never_landed ... ok`, `reconcile_never_mutates_the_server ... ok`; E2E suite → `reconcile_detects_orphan_and_ghost_detection_only ... ok` (exit 0) | `tests/calendar_reconcile.rs:162-204`: server hrefs include `bookie-2@bookie.ics` and an unrelated event; exactly one orphan with `booking_id NULL`; `tests/calendar_reconcile.rs:328-349`: every recorded request is `PROPFIND`. `src/calendar/reconcile.rs:180-207`: sole HTTP method constructed is `PROPFIND`; grep for `Method::PUT/DELETE/POST/PATCH` → `NO_MATCH` | **VERIFIED** (wiremock) |

## Required source checks

Commands and exact observed output:

```text
$ grep -nEi 'UPDATE[[:space:]]+bookings|bookings[[:space:]]+SET|bookings\.status[[:space:]]*=' src/calendar/saga.rs
NO_MATCH
$ grep -nE 'Method::(PUT|DELETE|POST|PATCH)|b"(PUT|DELETE|POST|PATCH)"' src/calendar/reconcile.rs
NO_MATCH
$ grep -nE 'Method::from_bytes|\.request\(' src/calendar/reconcile.rs
195:    let method = reqwest::Method::from_bytes(b"PROPFIND").expect("PROPFIND is a valid method name");
200:        .request(method, url)
```

- `src/calendar/saga.rs`: no `UPDATE bookings`, `bookings SET`, or `bookings.status =` mutation was found.
  The only booking mutations referenced are `models::set_calendar_pointer` / `clear_calendar_pointer` (pointer
  columns), consistent with the D-33 invariant documented at `src/calendar/saga.rs:25-28`.
- `src/calendar/reconcile.rs`: no mutating CalDAV method was found. The request construction at lines 195–204 uses
  `Method::from_bytes(b"PROPFIND")` only. Local writes target `calendar_reconcile_issues`, not the server.

## Environment check

```text
$ curl -sS --max-time 2 -o /dev/null -w 'HTTP %{http_code}\n' http://127.0.0.1:5232/
curl: (7) Failed to connect to 127.0.0.1 port 5232 after 0 ms: Could not connect to server
HTTP 000
$ command -v radicale
NOT_INSTALLED
```

## Gaps and residuals

1. **Live Radicale proof absent (environment)** — no Radicale server was running and the binary is not installed;
   `curl http://127.0.0.1:5232/` returned connection refused (HTTP 000). All criterion proofs are against wiremock
   and in-process fakes, which is the phase plan's declared proof surface. A live-Radicale interop run remains
   optional follow-up, not fabricated here.
2. **Dashboard visibility deferred** — ROADMAP criterion 3 mentions a visible warning state surfaced in the
   dashboard in Phase 6. This phase verifies the durable outbox state (`pending`/`dead`, `last_error`) and logs;
   the dashboard surface is explicitly out of scope until Phase 6 (`05-DISCUSSION-LOG.md` Gate 3).
3. **Independent verifier scope** — the five targeted suites above were run independently by the verifier.
   The subsequent full gate at `e11660e` was run by the orchestrator; its 375/0/0 result is recorded in the
   resolution update and is not attributed to the independent verifier.

## Verdict

All four ROADMAP success criteria were **verified by execution** at the wire level through the real production
flows (router, drain, saga, real `CaldavWriter`, reconcile) against wiremock. The targeted suites were fully green
(64/64). Following resolution of review findings CR-01 through CR-04, the full project gate passed at `e11660e`
with **375 passed / 0 failed / 0 ignored**. Status is `passed`; the optional live-Radicale proof and the Phase-6
dashboard surface remain explicitly out of scope and are not claimed as verified.
