---
status: resolved
critical: 0
warning: 4
info: 6
files_reviewed: 16
review_head: c016b3d
resolution_head: e11660e
---

# 05-REVIEW — Phase 5: Calendar Write-Back Saga

Scope: read-only review of the 16 source files named by the phase request at HEAD `c016b3d` (phase changes span 05-01..05-07; 05-08 is tests/docs only). Tests were used only to understand contracts; no test files are listed as reviewed. The orchestrator-reported gate (368 green, clippy clean) was not re-run in this read-only pass; the later full gate at `e11660e` is recorded in the resolution section below.

## Findings

| id | severity | file:line | finding | fix |
|----|----------|-----------|---------|-----|
| CR-01 | warning | src/booking/service.rs:361-367, 493-517 | Reschedule reads the write-back gate and the calendar pointer from the pool BEFORE `BEGIN IMMEDIATE`, then chooses the seeding leg from that stale snapshot. A concurrent drain can complete `calendar_create` (pointer stored) between the read and the move lock; the move then takes leg (3) and inserts another `calendar_create`. The partial unique index `ux_outbox_one_shot` does not cover calendar kinds (migrations/0008_outbox_sending_status.sql:60-62), so `INSERT OR IGNORE` is a plain insert and both rows drain. | Make the gate and pointer read executor-generic and read them through `&mut *tx` inside the same `BEGIN IMMEDIATE` as the move, or make the calendar leg derive entirely from in-tx state (`retarget` result + in-tx pointer read). Add a store constraint or explicit dedup for calendar one-shot kinds if pre-lock reads remain. |
| CR-02 | warning | src/db/outbox.rs:202-215, src/http/public.rs:1127-1130 | Cancel retires only `status='pending'` calendar rows. A calendar row already claimed by the drain (`status='sending'`) survives the cancel transaction; the saga then loads the now-cancelled booking and still issues PUT/DELETE. This is the same race class as the Phase-4 reminder finding CR-01, now applied to calendar writes. | Extend retirement to `status IN ('pending','sending')` for calendar kinds (or add a saga guard that skips/dead-letters rows whose booking is cancelled), and cover the claimed-row cancel interleaving with a contract test. |
| CR-03 | warning | src/calendar/saga.rs:236-242, 308-311, 331-337 | On a successful create/update with no response `ETag`, the saga stores `calendar_etag = ''` via `new.as_deref().unwrap_or("")` instead of leaving the pointer NULL. A later `calendar_update`/`calendar_delete` then takes the stored-pointer branch and sends `If-Match: ` with an empty value, instead of the intended no-pointer/create/no-If-Match behavior. `calendar_pointer()` itself treats either NULL half as no pointer, so the empty-string write bypasses that fail-closed rule. | Represent “no ETag” explicitly: clear the etag column (or store NULL) when the response has no ETag, and only enter update/delete when both pointer columns are non-NULL and non-empty. |
| CR-04 | warning | src/db/models.rs:975-981, src/calendar/saga.rs:94-103, src/calendar/reconcile.rs:96-107 | `write_back_calendars()` selects every row with `write_back = 1` without joining `calendar_connections cc ON cc.enabled = 1`. The later credential query does filter `cc.enabled = 1`, but only after target selection: a write-back row whose connection is disabled produces `Retry(CLASS_NO_CONNECTION)` forever in the saga (retry/dead-letter churn), and reconciliation returns `NoTarget` instead of cleanly disabling. It also makes the “exactly one” gate count disabled targets. | Filter write-back selection on the enabled connection in the SQL (join `calendar_connections` with `cc.enabled = 1`) and use the same predicate in `write_back_count`, so target selection, saga execution, and reconciliation share one definition of “enabled target”. |
| INF-01 | info | src/calendar/writer.rs:188-225, 230-339; src/calendar/saga.rs:108-126; src/calendar/reconcile.rs:108-123, 198-204 | Credential handling follows the intended single-exposure pattern: password bytes are bound to a local, used once for `basic_auth`, never logged; `CalWriteCtx` Debug redacts the password; writer/reconcile errors use static classes and drop reqwest error strings that could carry URLs. | No change required; keep the pattern when adding provider-specific auth. |
| INF-02 | info | src/calendar/writer.rs:196-203; src/calendar/reconcile.rs:189-193 | Writer and reconciliation both build requests through `ssrf::pinned_client`, which resolve-then-pins and disables redirects. Targets originate from discovered `calendars` rows; `write_to` only selects among those rows. | No change required; preserve the no-redirect and discovered-target invariants. |
| INF-03 | info | src/calendar/reconcile.rs:14-26, 121-235 | Reconciliation issues only PROPFIND; there is no PUT/DELETE/POST in the module. The response body is capped and error bodies are not logged. | No change required. |
| INF-04 | info | src/calendar/saga.rs:25-33, 165-207; src/ics.rs:324-403 | The saga does not update `bookings.status`; it only writes pointer columns. The write-back VEVENT uses a machine-generated UID and RFC-5545-escapes hand-spliced organizer/attendee values. | No change required. |
| INF-05 | info | src/booking/service.rs:262-273; src/http/public.rs:1119-1136 | Booking, reschedule, and cancel calendar seeds are placed inside their existing write transactions and are gated by `write_back_enabled`; default-disabled configuration seeds no calendar rows. | No change required for the atomic seed placement itself; see CR-01/CR-02 for the remaining race windows. |
| INF-06 | info | src/email/drain.rs:91-119, 213-255; src/db/outbox.rs:246-305 | Calendar rows use the same claim-before-execute path and the shared retry/dead resolution; `last_error` is passed through `sanitize_class`. Email rendering/sending remains on the existing non-calendar path. | No change required for the dispatch itself. |

## Verified invariants

- No credential or full Authorization header is logged in the reviewed writer/saga/reconcile paths; failure strings are static classes.
- CalDAV request targets are derived from discovered calendar rows and guarded by the SSRF pinned-client path; reconciliation accepts no caller-supplied URL.
- Reconciliation is detection-only at the CalDAV layer (PROPFIND only).
- The saga does not write `bookings.status`.
- ETags are captured and sent without trimming, re-quoting, or W/-normalization; the 412 path performs one re-read and one retry.
- Calendar seeds are in the booking/reschedule/cancel transactions and write-back defaults to disabled.
- The email drain path remains separate from the calendar-kind dispatch.

## Review resolution

- CR-01 — RESOLVED in `e11660e`: write-back gate and calendar pointer are read through the same `BEGIN IMMEDIATE` transaction as the reschedule move.
- CR-02 — RESOLVED in `e11660e`: cancellation retires pending and sending create/update rows; saga rejects cancelled bookings except for calendar deletion; late outbox transitions are conditional on `sending`.
- CR-03 — RESOLVED earlier in `5d15d9c`: missing response ETags remain `NULL`; conditional update/delete requires a non-empty stored ETag.
- CR-04 — RESOLVED in `e11660e`: write-back target selection and counting include only enabled calendar connections.

Full gate at `e11660e`: **375 passed / 0 failed / 0 ignored**, fmt and clippy clean. The optional live-Radicale
proof remains unperformed and is not represented as a live interop result.

## Residual notes

- The existing email-attachment ICS path still does not apply `escape_rfc5545` to its hand-spliced attendee lines; 05-04 explicitly records this as a deferred residual. It is not a new Phase-5 write-back defect, but it remains a security follow-up.
- The original review did not independently execute the full test suite; the later orchestrator gate at `e11660e` passed with 375/0/0.
