# Phase 5: Calendar Write-Back Saga — Context

**Gathered:** 2026-12-17
**Status:** Ready for planning
**Source:** ROADMAP/REQUIREMENTS + Phase-4 closeout scout + orchestrator discretion (yolo mode — defaults applied 2026-12-17, user-vetoable; see 05-DISCUSSION-LOG.md)

<domain>
## Phase Boundary

The booking promise completes: a confirmed booking writes a VEVENT into the host's chosen CalDAV calendar; reschedule/cancel update or delete it in place with verbatim ETag discipline; a failed calendar write NEVER unbooks the visitor — it retries via the durable outbox and records a visible warning state (surfaced in the dashboard in Phase 6). A reconciliation job finds orphan calendar events by the `bookie-` UID prefix.

**In scope:** CAL-04 (VEVENT write on confirm: TZID-qualified times, organizer, attendees, video link, description), CAL-05 (in-place update/delete via stored href+etag; `If-None-Match: *` on create, `If-Match` on update, 412 → re-read-retry), CAL-06 (failed write keeps booking confirmed, outbox retry with backoff, visible warning state; reconciliation by `bookie-` UID prefix).

**Out of scope:** dashboard surfaces for the warning state (Phase 6), host-side calendar management UI, XOAUTH2/native Google APIs (CAL-07 locked: bridge-only), CardDAV, scheduling messages (iMIP), sync-collection.
</domain>

<decisions>
## Implementation Decisions

### Where the CalDAV event pointer lives (D-27)
- **D-27 (default applied, yolo 2026-12-17):** Migration **0009** adds two nullable columns to `bookings`: `calendar_href TEXT` and `calendar_etag TEXT` (verbatim server value, never re-encoded). 1:1 with the booking — no new table; the existing FK CASCADE covers deletion. A CHECK constraint is NOT added (nullable pointers are legitimate pre-write state). The migration-count guard in tests/caldav_seeding.rs (migration_version_count_is_eight) must be updated to nine IN THE SAME PLAN.

### Which calendar gets the write (D-28)
- **D-28 (default applied, yolo 2026-12-17):** New `write_back INTEGER NOT NULL DEFAULT 0` column on `calendars` (same migration 0009), seeded from config at boot exactly like the D-11 connection seeder: a new optional `[calendar] write_to` string in config matches a discovered calendar by URL substring or display_name equality (case-insensitive, mirroring the `exclude_calendars` precedent). Zero or >1 matches at boot → warn + write-back DISABLED for the whole boot (fail-safe, never ambiguous); booking flow proceeds normally (the visitor's booking is never blocked by calendar config). The Phase-2 `CalendarProvider` read trait stays UNTOUCHED — write-back is a separate `CalendarWriter` seam (new trait or inherent methods on CaldavProvider; planner decides, records it).

### Outbox reuse for the saga (D-29)
- **D-29 (default applied, yolo 2026-12-17):** The write-back saga reuses the EXISTING `email_outbox` machinery (migration 0003's header explicitly anticipated "SMTP/CalDAV side effects" never inlined): new free-TEXT kinds `calendar_create`, `calendar_update`, `calendar_delete` (kind has no CHECK — no rebuild). The Phase-4 drain (`drain_once` in src/email/drain.rs) gains a kind-dispatch: email kinds render+send via SmtpTransport (unchanged), calendar kinds execute the CalDAV write via the writer seam and resolve via the SAME claim/mark_done/mark_retry/mark_dead + PD-31 backoff + sanitize_class last_error chokepoint. Claim-before-send (D-22) semantics apply identically: claim commits before any HTTP call. The drain-side per-kind enable flags stay email-only; calendar kinds are governed by D-28's write-back config (no per-kind email flag). Seeding: booking confirm transaction seeds `calendar_create` (same BEGIN IMMEDIATE as the Phase-4 outbox seeding); reschedule move re-times/re-points it to `calendar_update`; cancel seeds `calendar_delete` and retires pending calendar rows for the booking (same retirement mechanism as CR-01's cancel_pending_reminders).

### VEVENT content & UID (D-30)
- **D-30 (default applied, yolo 2026-12-17):** UID = `bookie-{booking_id}@bookie` (the `bookie-` prefix is the reconciliation key, CAL-06). VEVENT body reuses the src/ics.rs generator conventions (DTSTART;TZID host-zone wall time — never Z-suffixed; hand-rolled VTIMEZONE splicing precedent) extended with UID, ORGANIZER (from the SMTP `from` or a config host email), ATTENDEE lines (visitor + extras from attendees_json), DESCRIPTION (notes + video link). Attendee name/email values are RFC 5545 ESCAPED (comma/semicolon/newline/backslash) before interpolation — injection discipline is a threat-model item. The confirmation email's .ics attachment and the write-back VEVENT share the field map but NOT necessarily the same function (planner decides; no duplicated time-formatting logic).

### ETag discipline & 412 handling (D-31)
- **D-31 (locked by CAL-05/REQUIREMENTS):** Create: `PUT` (or POST to collection per provider) with `If-None-Match: *` — a 412/405 on create means the UID already exists → treat as update path. Update: `PUT` with `If-Match: <verbatim stored etag>`; 412 → re-read the event (GET the href, capture the new etag; if the event is GONE → re-create), then retry ONCE in-pass; a second failure falls to the normal outbox backoff. Delete: `DELETE` with `If-Match` when an etag is stored; 404 on delete = already gone = success (idempotent). The stored etag is updated on EVERY successful write (and on 412 re-read). Verbatim means byte-for-byte from the server response — never trimmed/re-quoted by us.

### Reconciliation job (D-32)
- **D-32 (default applied, yolo 2026-12-17):** A bounded reconciliation pass runs on the SAME 60 s drain tick infrastructure (a counter-gate: at most once per N ticks, default N=60 → hourly; constant in planner discretion) when write-back is enabled: PROPFIND the write-back calendar for `bookie-*` UIDs, compare against bookings rows; orphans (event exists, no matching live booking) and ghosts (live booking with confirmed status but no event and no pending outbox row) are RECORDED (tracing::warn + a visible state the Phase-6 dashboard can query — planner decides the minimal store: a `calendar_reconcile_issues` table or a bookings warning column; records the choice). Detection-only in this phase — automatic deletion of orphans is OUT of scope (destructive, needs dashboard confirmation in Phase 6+).

### Failure semantics (D-33)
- **D-33 (locked by CAL-06/ROADMAP criterion 3):** A failed calendar write NEVER touches the booking's confirmed status and never blocks the visitor. The outbox row retries with the PD-31 backoff (1m/5m/15m/1h, dead after 5 attempts) and `last_error` carries the sanitized failure class (sanitize_class chokepoint, ≤200 chars, no PII/credentials). "Visible warning state" = the dead/pending outbox row + structured logs in this phase; the dashboard surface is Phase 6.

### Claude's Discretion (planner must DECIDE and RECORD each)
- Writer seam shape: extend the `CalendarProvider` trait vs a separate `CalendarWriter` trait vs inherent CaldavProvider methods (the read trait's fail-closed contract and its wiremock tests must not regress).
- Migration 0009 shape: one file for all three changes (bookings columns + calendars.write_back + guard test update) vs split.
- Reconciliation store (table vs column) and the hourly counter constant.
- How the drain kind-dispatch is structured without bloating drain.rs (a `calendar` module beside `email` is the likely shape).
- PUT target URL construction (calendar collection URL + UID resource name vs PROPFIND-resolved) and provider quirks to gate (Nextcloud/Radicale/iCloud differences the Phase-2 discovery already surfaced).

## Security requirements (MANDATORY — threat model, ASVS L1, block-on-high)

1. **CalDAV credential secrecy** — password_bytes stays opaque-at-rest (SEC-04); writer requests never log credentials or full auth headers; extend the existing no-leak test pattern.
2. **SSRF discipline** — the write-back calendar URL comes from DISCOVERED calendars (Phase-2 SEC-02 guard already covers connection URLs); any writer-side URL construction must not accept arbitrary user input; the config `write_to` matcher only SELECTS among discovered calendars, never invents hosts.
3. **VEVENT injection** — attendee names/emails/notes are RFC 5545-escaped before interpolation (a crafted name must not inject CRLF/structure into the VEVENT); UID is machine-generated (`bookie-{id}`), never user-controlled.
4. **ETag verbatim handling** — stored etags are compared/sent byte-for-byte; no parsing that could be spoofed into skipping a conditional.
5. **PII minimization** — logs carry booking id + kind + attempts only (PD-42 discipline extends to calendar kinds); reconciliation warnings must not dump attendee PII into logs.
</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Requirements & roadmap
- `.planning/ROADMAP.md` — Phase 5 section: success criteria 1–4, `**Mode:** mvp`.
- `.planning/REQUIREMENTS.md` — CAL-04, CAL-05, CAL-06 (traceability: Phase 5, Pending).

### Existing machinery (build on these — do not duplicate)
- `src/calendar/caldav.rs` — CaldavProvider (read-only busy_read; `Method::from_bytes` precedent for REPORT at :504/:604; fail-closed health aggregation D-13; single-flight per connection). The writer seam extends this surface WITHOUT regressing the read contract or its wiremock tests.
- `src/calendar/mod.rs` — `CalendarProvider` trait (:104) + BusyRead/ProviderError/CalendarHealth; NoopProvider stub (calendar-less installs keep working — write-back must be inert there, gate on D-28 config).
- `src/calendar/discovery.rs` — calendar discovery + the `calendars` table seeding (D-11/D-12 precedent for the `write_to` matcher).
- `migrations/0002_bookings.sql` — bookings schema (local_start/zone_id source of truth TIME-01/D-07; utc_* derived; status CHECK pending/confirmed/cancelled; video_url D-09).
- `migrations/0003_outbox_tokens.sql` — email_outbox (kind free TEXT — header explicitly anticipates CalDAV side effects; ix_outbox_due).
- `migrations/0004_calendar.sql` + `0005` — calendar_connections (password_bytes opaque BLOB SEC-04) + calendars (url, display_name, check_busy); 0005 shows the ALTER TABLE ADD COLUMN precedent for 0009.
- `src/db/outbox.rs` — seed_one_shot/seed_notice/claim/mark_done/mark_retry/mark_dead/due_rows/recover_orphans/cancel_pending_reminders (CR-01), retiming_pending_reminders (CR-02); BACKOFF_SECS/MAX_ATTEMPTS; DATETIME_FMT convention (chrono Utc at the boundary, never SQLite datetime-now strings).
- `src/email/drain.rs` — drain_once (the only send path; claim-before-send; sanitize_class last_error chokepoint; DRAIN_LIMIT 50) — the kind-dispatch extends here per D-29.
- `src/booking/service.rs` — book() claim transaction (Phase-4 seeding precedent: confirmation + reminders inside the same BEGIN IMMEDIATE; OutboxSeedPolicy PD-39), reschedule() (PD-36 re-timing + CR-02 guard), cancel flip+seed+retirement (CR-01) — calendar row seeding joins these same transactions.
- `src/ics.rs` — build_ics + VTIMEZONE hand-rolling + DTSTART;TZID convention (D-30 reuse).
- `src/main.rs` — serve(): the 60 s tick + DrainGate single-flight (reconciliation rides the same infrastructure per D-32).
- `tests/common/mod.rs` — harness (FakeTransport, router_with_mail, memory_store_seeded, fixed_now); wiremock fixtures for CalDAV exist from Phase 2 (tests/caldav*.rs) — the writer's tests follow that precedent (live-credential tests gate on env vars, skip honestly).

### Project gate (every wave, in order)
1. `cargo fmt` BEFORE staging.
2. `cargo clippy --all-targets -- -D warnings`.
3. `cargo test` — aggregate: sum all `test result` lines. Baseline to beat: **283 passed / 0 failed / 0 ignored** (HEAD 4137f83-line era; Phase 4 final).

### Known pitfalls to encode in plans
- sqlx `migrate!` does not track `migrations/` for recompilation — touch a src file after adding 0009.
- `migration_version_count_is_eight` (tests/caldav_seeding.rs) → nine in the same plan.
- Widening a CHECK needs the 12-step rebuild (0006/0008 precedent) — D-27/D-28 add NULLABLE columns/defaults, no CHECK widening expected; verify.
- Rust struct literals with a password field: bind the SecretString to a local first (editor scrubbing gotcha).
- Clippy -D warnings covers test targets; no sqlite3 CLI (python3 -c); kill servers by exact PID; askama/template re-embed needs a src touch.
</canonical_refs>