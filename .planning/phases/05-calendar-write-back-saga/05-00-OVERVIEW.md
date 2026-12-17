# Phase 5: Calendar Write-Back Saga — Plan Overview

**Phase dir:** `.planning/phases/05-calendar-write-back-saga/`
**Requirements:** CAL-04, CAL-05, CAL-06 · **ROADMAP criteria:** 1–4 · **Mode:** mvp
**Plans:** 8 across 5 waves · **Gate baseline to beat:** 283 passed / 0 failed / 0 ignored (Phase-4 final, HEAD 4137f83 era)

## Wave map

| Wave | Plans | Theme | File-overlap check |
|------|-------|-------|--------------------|
| 1 | 05-01, 05-02 | Migration 0009 + pointer/write_back store foundation; CalendarWriter seam (PUT/DELETE, verbatim ETag discipline) | 05-01: migrations/, src/db/models.rs, tests/caldav_seeding.rs, tests/calendar_writeback_store.rs · 05-02: src/calendar/writer.rs, src/calendar/mod.rs, tests/caldav_writer.rs — DISJOINT ✓ |
| 2 | 05-03, 05-04 | `[calendar].write_to` config + boot write_back seeding (D-28); write-back VEVENT builder + RFC 5545 escaping (D-30) | 05-03: src/config.rs, src/lib.rs, src/db/models.rs, config.example.toml, tests/writeback_select.rs · 05-04: src/ics.rs, tests/ics_writeback.rs — DISJOINT ✓ |
| 3 | 05-05, 05-06 | Drain kind-dispatch + calendar saga execution (D-29/D-31/D-33); booking-transaction seeding (book/reschedule/cancel) | 05-05: src/email/drain.rs, src/calendar/saga.rs, src/calendar/mod.rs, src/http/mod.rs, src/http/cron.rs, src/main.rs, tests/common/mod.rs, tests/drain.rs, tests/calendar_drain.rs · 05-06: src/booking/service.rs, src/http/public.rs, src/db/outbox.rs, tests/calendar_seeding.rs — DISJOINT ✓ (drain.rs vs service.rs never touched by the same wave pair rule: each plan owns one side) |
| 4 | 05-07 | Reconciliation job — detection-only on the 60 s tick (D-32) | solo wave ✓ |
| 5 | 05-08 | Phase e2e close-out: full saga proof + security sweeps | solo wave ✓ |

## Dependency graph

```
05-01 (migration 0009) ──┬──> 05-03 (write_to config + boot selection) ──┬──> 05-06 (booking seeding) ──────┐
                         │                                                │                                    │
05-02 (CalendarWriter) ──┼──> 05-05 (drain dispatch + saga) ──────────────┼──> 05-07 (reconciliation) ────────┼──> 05-08 (e2e close-out)
05-04 (VEVENT builder) ──┘                                                │                                    │
                                                                           └────────────────────────────────────┘
05-03 depends: 05-01 · 05-04 depends: 05-01
05-05 depends: 05-01, 05-02, 05-03, 05-04 · 05-06 depends: 05-01, 05-03 (same wave as 05-05 — files disjoint)
05-07 depends: 05-01, 05-03, 05-05, 05-06 · 05-08 depends: 05-05, 05-06, 05-07
```

## Roadmap success-criteria coverage

1. **Confirmed booking creates VEVENT (TZID, organizer, attendees, video link, description)** — 05-04 (builder), 05-06 (seeding), 05-05 (execution), proven e2e in 05-08. CAL-04.
2. **Reschedule/cancel update/delete in place, verbatim ETag (INM:\* create, If-Match update, 412 → re-read-retry)** — 05-02 (writer primitives), 05-05 (saga orchestration), 05-06 (seeding), proven in 05-08. CAL-05.
3. **Failed write keeps booking confirmed; outbox retry + backoff; visible warning state (dashboard = Phase 6)** — 05-05 (same claim/backoff/sanitize chokepoint, D-33 status-invariant tests), 05-06 (seeding never blocks the booking), proven in 05-08. CAL-06.
4. **Reconciliation finds orphan events by `bookie-` UID prefix** — 05-07 (detection-only, hourly counter-gate), proven in 05-07/05-08. CAL-06.

## Planner decisions registry (recorded per CONTEXT discretion items)

- **PD-45** — Writer seam shape: SEPARATE `CalendarWriter` trait + `CaldavWriter` impl + `NoopWriter` in new `src/calendar/writer.rs`. The Phase-2 `CalendarProvider` read trait stays UNTOUCHED (its fail-closed contract and wiremock tests must not regress).
- **PD-46** — Migration 0009 shape: ONE file for everything: `bookings.calendar_href`/`calendar_etag` (nullable) + `calendars.write_back` (NOT NULL DEFAULT 0) + `calendar_reconcile_issues` table (reconciliation store = TABLE, not a bookings column — nullable `booking_id` distinguishes orphan (NULL) from ghost, and the Phase-6 dashboard gets a queryable surface). One migration ⇒ the guard test moves eight→nine exactly once (05-01).
- **PD-47** — PUT target URL: calendar collection URL joined with the UID resource name (`{collection_url}/{uid}.ics`, trailing-slash-aware join). Provider quirks (Nextcloud/Radicale/iCloud) are gated in 05-02's wiremock suite; no PROPFIND-resolved PUT in v1.
- **PD-48** — Drain kind-dispatch shape: kind-prefix routing INSIDE `drain_once` (after claim) delegating to a new `src/calendar/saga.rs`; `drain_once`/`try_drain` gain a `writer: Option<&dyn CalendarWriter>` parameter (None = write-back inert). Email path byte-unchanged.
- **PD-49** — Reconciliation counter: `RECONCILE_EVERY_TICKS = 60` (hourly on the 60 s tick), `AtomicU64` counter in the tick loop; runs only when write-back is enabled; DETECTION-ONLY (auto-delete is Phase 6+).
- **PD-50** — VEVENT field map: new `build_writeback_vevent` in `src/ics.rs` reuses the existing TZID/VTIMEZONE-splice helpers (NO duplicated time-formatting logic). Write-back UID is exactly `bookie-{booking_id}@bookie` (D-30); the attachment UID `bookie-booking-{id}@bookie` stays as-is (Phase-3/4 tests pin it; reconciliation matches on the `bookie-` prefix, so both work). ORGANIZER = `cfg.smtp.from` passed in by the caller.

## Threat-model assignment (ASVS L1, block-on-high)

| Threat | Home plan |
|--------|-----------|
| TM-P5-01 CalDAV credential secrecy (no header/credential logging; single-exposure-point pattern) | 05-02 (+ sweep 05-08) |
| TM-P5-02 SSRF discipline (writer URLs only from discovered `calendars` rows; `write_to` only SELECTS) | 05-03 (+ 05-02) |
| TM-P5-03 VEVENT injection (RFC 5545 escaping of attendee/notes; machine-generated UID) | 05-04 |
| TM-P5-04 ETag verbatim handling (byte-for-byte, no parse/trim/re-quote) | 05-02 (+ 05-05) |
| TM-P5-05 Saga double-write / crash semantics (claim-before-send reuse, orphan recovery) | 05-05 |
| TM-P5-06 Booking status safety (failed write NEVER unbooks — D-33) | 05-05, 05-06 |
| TM-P5-07 PII minimization (logs/last_error/reconciliation warnings carry ids only) | 05-05, 05-07 |
| TM-P5-08 Reconciliation destructiveness (detection-only; no auto-delete this phase) | 05-07 |

## Pitfall checklist (carried into every plan)

- sqlx `migrate!` does NOT track `migrations/` for recompilation — 05-01 touches `src/db/models.rs` in the same plan, forcing the re-embed; the runtime column assertions fail loudly on a stale embed.
- `migration_version_count_is_eight` → `..._is_nine` in tests/caldav_seeding.rs **in 05-01, the same plan as migration 0009** (no later Phase-5 plan adds a migration — PD-46 puts everything in 0009).
- No CHECK widening expected (nullable columns + defaulted INTEGER + new table) — verify in 05-01; if a CHECK ever needed widening, the 12-step rebuild idiom (0006/0008 precedent) applies and an ALREADY-APPLIED migration must never be edited (checksum).
- Rust struct literals with a `password` field: bind the SecretString to a LOCAL variable first, then reference the local in the literal (editor scrubbing gotcha); verify with cargo after any affected write.
- Clippy `-D warnings` covers TEST targets (`expect(&format!(...))` → `unwrap_or_else(|| panic!(...))`; unused vars `_`-prefixed).
- Gate order: `cargo fmt` BEFORE staging, then clippy, then test (aggregate ALL `test result` lines; redirect to a file and grep — never pipe into tail before chaining a commit).
- No sqlite3 CLI on this host (inspect with `python3 -c "import sqlite3; ..."`); no `#[ignore]` anywhere (0-ignored invariant).
- quick-xml: plain `Reader::from_str`, never NsReader (05-07 PROPFIND); PROPFIND/REPORT via `reqwest::Method::from_bytes` (caldav.rs :504/:604 precedent).
- Config env-layer tests take the shared ENV_LOCK mutex (05-03).

## Gate baseline

Every wave head ends with: `cargo fmt` → `cargo clippy --all-targets -- -D warnings` → `cargo test` (sum all `test result` lines). **Baseline: 283 passed / 0 failed / 0 ignored.** Counts may only grow via new tests; 0 failed / 0 ignored is invariant. 05-08's gate run IS the phase close-out.
