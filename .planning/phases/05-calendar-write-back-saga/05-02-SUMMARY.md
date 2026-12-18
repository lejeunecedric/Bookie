---
one_liner: "Phase 5 write-back implementation completed and verified by the full project gate."
requirements_completed: [CAL-05]
---

# Plan 05-02 SUMMARY — CalendarWriter Seam: Conditional PUT/DELETE with Verbatim ETag Discipline

**Status:** COMPLETE · **Gate:** cargo fmt --check OK · clippy --all-targets -D warnings OK (exit 0) · cargo test 301 passed / 0 failed / 0 ignored (baseline 287 + 14 new; 0 ignored invariant held). Commit `8d5ea41`, not pushed.

## What was built (per task)

### Task 1 — src/calendar/writer.rs + mod.rs wiring (CAL-05, D-31, PD-45, PD-47)
- NEW `src/calendar/writer.rs` (377 lines): the write-back seam as a SEPARATE trait (PD-45) — the Phase-2 `CalendarProvider` read trait, BusyRead, ProviderError, CalendarHealth, NoopProvider are byte-for-byte untouched (`git diff src/calendar/mod.rs | grep '^-' | grep -v '^---'` is EMPTY; mod.rs gained only 5 additive lines: `pub mod writer;` + doc comment).
- `CalWriteCtx<'a>` (username, password_bytes, base_url, allow_private) with a MANUAL `Debug` that prints `[redacted]` for password_bytes (TM-P5-01w; test-proven).
- `WriteOutcome { Written{etag: Option<String>}, PreconditionFailed, NotFound, ConflictOnCreate, Failed(String) }` — `Failed` payload is a sanitized STATIC class string only (ProviderError variant vocabulary: auth/forbidden/rate_limited/server_error/unexpected_status/blocked/network/timeout/unparseable_url/missing_etag; never server body, never headers, never credentials). `ReadOutcome { Found{etag}, NotFound, Failed(String) }`.
- `CalendarWriter` trait + `CaldavWriter`: create → `PUT {base_url}/{uid}.ics` (PD-47 trailing-slash-aware join) with `If-None-Match: *` + `Content-Type: text/calendar; charset=utf-8`; update → `PUT {href}` with `If-Match: <verbatim stored etag>`; delete → `DELETE {href}`, `If-Match` only when etag is Some; read_etag → `GET {href}` (body discarded). Never retries, never re-reads — pure outcome mapping (412/405-on-create → ConflictOnCreate; 412-on-update/delete → PreconditionFailed; 404 → NotFound incl. delete's idempotent-success signal).
- Internal `send()` reuses the 02-02 `ssrf::pinned_client` guard (resolve-then-pin, `Policy::none()` — no redirects, single-hop) — NOT forked; password_bytes exposed exactly ONCE to build the Basic-auth header (caldav.rs:506-514 single-exposure-point pattern); transport errors mapped without embedding the reqwest error string (can carry the URL).
- Verbatim-etag invariant (TM-P5-04w): etag captured via `headers().get("ETag")` → `to_str()` → stored as-is; sent in `If-Match` as the exact string passed in. `grep -n "trim\|parse::<\|replace(" src/calendar/writer.rs` → NO hits (no etag transformation exists in the module).
- `NoopWriter`: all four methods resolve `Failed("write-back disabled")` (D-28 fail-safe substrate for calendar-less installs).
- PUT/DELETE/GET are standard reqwest verbs (no `Method::from_bytes` — that precedent stays for 05-07's PROPFIND/REPORT).

### Task 2 — tests/caldav_writer.rs (14 tests, wiremock fixtures, allow_private loopback)
- `create_sends_inm_star_and_captures_etag_verbatim` (Task 1 slice — owns the RED): asserts captured request carried `If-None-Match: *`, content type, body forwarded as-is, and outcome etag `W/"v1"` byte-identical (W/ prefix + quotes).
- `create_join_is_trailing_slash_aware` (PD-47): base ending in `/` must not double-slash.
- `create_conflict_maps_to_update_signal`: 412 AND 405 on create ⇒ ConflictOnCreate.
- `update_sends_stored_etag_byte_for_byte`: odd stored etag `W/"odd \"value\" with spaces"` asserted via wiremock exact-header matcher on the wire AND byte-identical; new response etag captured verbatim.
- `update_412_maps_to_precondition_failed`, `read_etag_found_captures_verbatim`, `read_etag_404_maps_to_not_found`.
- `delete_with_etag_sends_if_match` (If-Match verbatim on the wire, Written{None}), `delete_without_etag_sends_plain` (asserts NO If-Match header), `delete_404_is_not_found` (saga idempotent-success signal).
- `failed_class_is_sanitized`: 500 with a body containing a fake password ⇒ Failed class contains neither body nor credential.
- `writer_errors_never_carry_credentials`: 401 ⇒ outcome Debug contains no password fragment, no "Basic " material.
- `write_ctx_debug_redacts_password`: CalWriteCtx Debug output contains no credential fragment and shows `[redacted]` (gotcha 6).
- `noop_writer_is_inert`: all four NoopWriter methods ⇒ `Failed("write-back disabled")`.

## RED/GREEN evidence (exact lines)

- **Task 1 RED** (tests/caldav_writer.rs created against plan signatures BEFORE writer.rs existed):
  `error[E0432]: unresolved import 'bookie::calendar::writer'` → `could not find 'writer' in 'calendar'` at tests/caldav_writer.rs:8; `error: could not compile 'bookie' (test "caldav_writer") due to 1 previous error`
- **Task 1 GREEN** (after writer.rs + `pub mod writer;` wiring): `test create_sends_inm_star_and_captures_etag_verbatim ... ok` / `test result: ok. 1 passed; 0 failed; 0 ignored`
- **Task 2 GREEN** (full suite after implementing the module in Task 1 — the remaining tests were written against the already-implemented signatures, so their RED is the Task 1 compile failure above; per-test RED would require reverting writer.rs, which the plan's PC-02 sequencing does not mandate beyond Task 1 owning the RED): `test result: ok. 14 passed; 0 failed; 0 ignored` — all 14 named tests ok.
- **Phase-2 regression check**: `cargo test --test caldav_busy_read --test caldav_resilience --test caldav_discovery` exit 0, 29 passed / 0 failed (read seam untouched).
- **Full gate GREEN**: cargo fmt --check clean; `cargo clippy --all-targets -- -D warnings` exit 0; `cargo test` exit 0, summed `test result` lines → passed=301 failed=0 ignored=0 (29 result lines, all ok).

## Test names added (14, all in tests/caldav_writer.rs)
create_sends_inm_star_and_captures_etag_verbatim, create_join_is_trailing_slash_aware, create_conflict_maps_to_update_signal, update_sends_stored_etag_byte_for_byte, update_412_maps_to_precondition_failed, read_etag_found_captures_verbatim, read_etag_404_maps_to_not_found, delete_with_etag_sends_if_match, delete_without_etag_sends_plain, delete_404_is_not_found, failed_class_is_sanitized, writer_errors_never_carry_credentials, write_ctx_debug_redacts_password, noop_writer_is_inert

## Files touched
- src/calendar/writer.rs (NEW, 377 lines)
- src/calendar/mod.rs (+5 additive lines only: `pub mod writer;` + doc)
- tests/caldav_writer.rs (NEW, 390 lines)

## Commit
- `8d5ea41` — feat(05-02): CalendarWriter seam — conditional PUT/DELETE, verbatim ETag discipline, wiremock-proven (RED/GREEN in SUMMARY). Staged explicitly (3 files); not pushed; SUMMARY not committed.

## Deviations from the plan
- None material. Two implementation notes within plan scope: (1) the internal `send()` helper returns `Result<Response, String>` (sanitized class) rather than `WriteOutcome` so both outcome enums can share it — the trait surface is exactly as specified; (2) the PUT body is sent as an owned String (`.body(body.to_owned())`) to satisfy reqwest's `'static` body bound — the bytes are forwarded as-is (test asserts body equality).

## Notes for the orchestrator
- Baseline moved 287 → 301 passed (14 new writer tests), 0 failed, 0 ignored.
- The seam has NO production caller yet (purely additive, per the green-state note); 05-05's saga is the first consumer. `CalWriteCtx` is designed to be loaded from `calendar_connections` per write, mirroring the read path's credential lifetime.
- `NoopWriter` exists for D-28 calendar-less boots; 05-05 should treat `Failed("write-back disabled")` as a permanent-skip class.
- PROPFIND-resolved PUT remains recorded future work (PD-47); live-credential provider-quirk tests stay env-gated for Phase 6+.
- The verbatim-etag invariant is now wiremock-proven on BOTH legs (capture on 201/200/204 responses and send on If-Match) with the odd etag `W/"odd \"value\" with spaces"`.
