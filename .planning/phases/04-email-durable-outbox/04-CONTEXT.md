# Phase 4: Email & Durable Outbox — Context

**Gathered:** 2026-12-17
**Status:** Ready for planning
**Source:** ROADMAP/REQUIREMENTS + Phase-3 handoff + orchestrator discretion (yolo mode — defaults applied 2026-12-17, user-vetoable; see 04-DISCUSSION-LOG.md)

<domain>
## Phase Boundary

Every outbound side effect (confirmation email with .ics attachment, cancellation/reschedule notices, 24 h and 1 h reminders) flows through the durable SQLite `email_outbox` table, drained by an in-process scheduler tick — never inline in an HTTP request — and survives restarts without double-sending. SMTP submission uses lettre with rustls (no native-tls — musl static-binary constraint).

**In scope:** MAIL-01 (confirmation + .ics to visitor), MAIL-02 (cancellation/reschedule notices to affected parties), MAIL-03 (idempotent 24 h + 1 h reminders), MAIL-04 (SMTP via TOML/env, :587 authenticated, rustls; per-type enable/disable + template customization), MAIL-05 (all side effects via durable outbox with status/attempts/next_retry_at), DEPLOY-05 (in-process tick + optional POST /api/cron/run gated by a required CRON_SECRET).

**Out of scope:** calendar write-back saga (Phase 5), dashboard host-side UI (Phase 6), OAuth/proprietary mail APIs (forbidden by project constraints), push/webhook notifications.
</domain>

<decisions>
## Implementation Decisions

### Email templates & customization (D-20)
- **D-20 (default applied, yolo 2026-12-17):** Templates are **askama** templates (project convention: askama + rust-embed), rendered server-side; the confirmation email attaches the .ics produced by the existing `src/ics.rs` generator (reuse — do not duplicate). MAIL-04 "template customized" is satisfied by an `[email]` config section: per-type `enabled` flags plus an optional on-disk template-override directory that shadows the embedded templates at render time. No DB-stored templates in this phase.
- **Single emission path (carries PD-27):** emailed reschedule/cancel links are the SAME tokenized links the confirmation page renders — reuse `src/booking/tokens.rs` `issue_pair` and the per-booking `confirm_secret` from `src/booking/service.rs`. One issuance path, no parallel token mechanism.

### Outbox kind vocabulary & idempotency (D-21)
- **D-21 (default applied, yolo 2026-12-17):** `kind` vocabulary: `confirmation`, `reminder_24h`, `reminder_1h`, `cancellation`, `reschedule`. The `kind` column in migration 0003 is free TEXT (no CHECK), so no table rebuild is needed for the vocabulary. Migration **0008** adds a **partial unique index** on (booking_id, kind) restricted to the one-shot kinds (confirmation, reminder_24h, reminder_1h) so duplicate seeding is impossible (INSERT OR IGNORE); cancellation/reschedule may repeat per booking, so they stay non-unique. Reminder rows are seeded at booking time inside the same claim transaction with `next_retry_at` = start−24 h / start−1 h; a reschedule updates the pending reminder rows' `next_retry_at` (planner decides update vs re-seed). The existing test `migration_version_count_is_seven` (tests/caldav_seeding.rs) must be updated to eight in the same plan that adds 0008.

### Exactly-once drain semantics (D-22)
- **D-22 (default applied, yolo 2026-12-17):** True exactly-once is impossible with plain SMTP; success criterion 3 prioritizes **no double-send**. Mechanism: migration 0008 also widens the `status` CHECK to include `sending` (full 12-step table-rebuild idiom — precedent: migration 0006; SQLite cannot ALTER a CHECK in place). Drain claims a row with `UPDATE ... SET status='sending', attempts=attempts+1 WHERE id=? AND status='pending'` BEFORE any SMTP call; on success → `done` + `sent_at`; on failure → back to `pending` with exponential-backoff `next_retry_at`, or `dead` after max attempts (default 5) with `last_error` recorded. At boot, rows stuck in `sending` (crash mid-send) are marked `dead` with `last_error='interrupted by restart'` and logged — never auto-retried, so a restart can never double-send; the loss is visible, not silent.

### Retry / backoff (D-23)
- **D-23 (default applied, yolo 2026-12-17):** Exponential backoff keyed on attempts: 1 min, 5 min, 15 min, 1 h, 4 h; after the 5th failed attempt the row goes `dead`. Exact constants are planner discretion. Never drop silently: `dead` rows keep `last_error`.

### Notification recipients (D-24)
- **D-24 (default applied, yolo 2026-12-17):** The visitor is the affected party for every email type. Additionally, cancellation/reschedule notices go to the host when an optional notify email is configured (new optional field on `[host]`, e.g. `notify_email`); unset → visitor-only, no error. Confirmation and reminders are visitor-only.

### Scheduler tick & cron endpoint (D-25)
- **D-25 (default applied, yolo 2026-12-17):** One `tokio::time::interval` loop (STACK.md decision: interval+SQL, not tokio-cron-scheduler) spawned in `serve()` next to the axum server; interval between 30 and 120 s (planner discretion — reminder granularity is 1 h, so 60 s is ample). The tick runs one drain pass: select due rows (status pending, next_retry_at <= now), claim, send. `POST /api/cron/run` triggers one drain pass on demand and is gated by a **required** CRON_SECRET (SecretString in config with env override): compared in constant time, never logged; when the secret is unset the endpoint answers 503 (feature disabled) — never 404 ambiguity, never unauthenticated.

### SMTP client (D-26)
- **D-26 (locked by STACK.md/REQUIREMENTS):** lettre 0.11 with feature `tokio1-rustls-tls` (default native-tls DISABLED — breaks musl static builds). `SmtpSection` already exists in src/config.rs (host, port, username, password as SecretString, from) — reuse it; submission on :587 STARTTLS per MAIL-04. Credentials never logged (existing Debug-leak test pattern extends to email).

### Claude's Discretion (planner must DECIDE and RECORD each)
- Exact backoff constants within D-23's shape; tick interval within D-25's range.
- Email HTML layout; whether to add a plain-text alternative part.
- Test seams: an injectable SMTP transport trait (fake transport in tests — no live SMTP in the suite) and clock injection reusing the existing `AppState.clock` seam.
- How the template-override directory resolves (path resolution, missing-file fallback to embedded).
- Reminder-row reschedule handling: update `next_retry_at` in place vs delete+re-seed (unique index must not collide).

## Security requirements (MANDATORY — threat model, ASVS L1, block-on-high)

Security gate is ON. Every plan must carry a threat_model covering at least:
1. **CRON_SECRET handling** — constant-time comparison, never logged, 503 when unset, no timing oracle on the header/body compare.
2. **SMTP credential secrecy** — SecretString at rest and in Debug; no credential in logs/errors (extend the existing no-leak test pattern).
3. **PII minimization** — emails and logs must not leak more attendee PII than necessary; `last_error` must never embed message bodies or credentials.
4. **Cron endpoint abuse** — the endpoint must not be a DoS amplifier (drain pass is bounded; rate limiter or single-flight guard at planner discretion).
</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Requirements & roadmap
- `.planning/ROADMAP.md` — Phase 4 section: success criteria 1–4, `**Mode:** mvp`.
- `.planning/REQUIREMENTS.md` — MAIL-01..05, DEPLOY-05 (traceability rows: Phase 4, Pending).

### Existing machinery (build on these — do not duplicate)
- `migrations/0003_outbox_tokens.sql` — `email_outbox` (id, booking_id FK CASCADE, kind free TEXT, status CHECK pending/done/dead, attempts, next_retry_at, last_error, sent_at) + `ix_outbox_due` index. NOTE: `kind` has NO CHECK — vocabulary needs no rebuild; `status` CHECK DOES — widening needs the 12-step rebuild (precedent: `migrations/0006_kmeet_video_mode.sql`).
- `migrations/0006_kmeet_video_mode.sql` — the table-rebuild idiom to copy for the status CHECK widening.
- `src/booking/service.rs` — `book()` claim transaction (BEGIN IMMEDIATE): the atomicity anchor — outbox rows (confirmation + reminders) must be inserted in the SAME transaction. Also `new_confirm_secret()` / `confirm_secret` issuance.
- `src/booking/tokens.rs` — `issue_pair` (reschedule/cancel token issuance; single emission path per PD-27).
- `src/http/public.rs` — `book()` handler and `confirmation_view` (anchor points; Phase 3 added the confirm_secret gate).
- `src/ics.rs` — existing .ics generator (DTSTART;TZID convention, hand-rolled VTIMEZONE) — reuse for the attachment.
- `src/config.rs` — `SmtpSection` (~line 192) already parsed-but-inert; `[host]` HostSection (~line 92); SecretString pattern; the Debug no-leak test (~line 1011).
- `src/main.rs` — `serve()` (~line 96): where the tick loop spawns next to the axum server + graceful shutdown.
- `src/db/mod.rs` + `src/db/models.rs` — store/query patterns (sqlx 0.9, chrono forced project-wide).
- `tests/common/mod.rs` — harness API: `test_runtime_config()`, `memory_store_seeded`, `router_for`, `get` (2-tuple), `post_form` (3-tuple); frozen clock 2026-12-07 08:00 UTC; form fields name/email/slot/notes.
- `config.example.toml` — existing `[smtp]` block (~line 101) to extend with the `[email]` section.

### Project gate (every wave, in order)
1. `cargo fmt` BEFORE staging.
2. `cargo clippy --all-targets -- -D warnings`.
3. `cargo test` — aggregate: sum all `test result` lines (trailing doc-target line can show 0 tests). Baseline to beat: **216 passed / 0 failed / 0 ignored**.

### Known pitfalls to encode in plans
- sqlx `migrate!` does not track `migrations/` for recompilation — touch a src file after adding 0008 before the next test run.
- `migration_version_count_is_seven` (tests/caldav_seeding.rs) breaks on any new migration — update in the same plan.
- Live-credential tests (real SMTP): gate on an env var, skip honestly when absent, never fabricate credentials.
- Clippy `-D warnings` includes test targets; `expect(&format!(...))` → `unwrap_or_else(|| panic!(...))`.
</canonical_refs>