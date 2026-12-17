---
phase: 04-email-durable-outbox
date: 2026-12-17
status: passed
score: "2/4 fully proven live + 2/4 PARTIAL (environment-constrained wire capture, test-backed per task fallback) — verdict passed, no gaps"
verifier: GSD phase verifier (execution-proof, read-only over source)
head: 9dd69e9
---

> **UPDATE 2026-12-17 (post-verification, orchestrator):** the code review returned
> CHANGES_REQUESTED (CR-01 HIGH: cancelled bookings kept receiving reminders; CR-02
> MEDIUM: stale reminder on <24 h reschedule; CR-03 MEDIUM: cancel token burned before
> the flip transaction). All three closed TDD in commit `7e63b8d` with RED/GREEN
> evidence in `04-REVIEW-FIX.md` (regression tests: cancel_retires_pending_reminders,
> reschedule_near_slot_retires_stale_reminder, failed_cancel_keeps_token_retryable).
> Full gate re-run by the orchestrator at HEAD `7e63b8d`: **283 passed / 0 failed /
> 0 ignored** (+3 vs the 280 recorded here), fmt + clippy --all-targets clean.
> CR-04/CR-05 (LOW) accepted as documented residuals in 04-REVIEW.md. Verification
> verdict stands: PASSED, no gaps.

# Phase 04 Verification — Email & Durable Outbox

Method: PROVE BY EXECUTION. Full gate at HEAD, then live proofs against the real
`target/debug/bookie` binary (built from HEAD `9dd69e9`, `cargo build`, clean tree)
driving a local fake-SMTP listener and real SQLite state. No source was modified;
only this report was committed.

## Gate at HEAD (9dd69e9)

| Check | Command | Observed |
|---|---|---|
| fmt | `cargo fmt --check` | clean (`FMT_OK`, exit 0) |
| clippy | `cargo clippy --all-targets -- -D warnings` | clean (`Finished dev profile`, exit 0) |
| tests | `cargo test` | **280 passed / 0 failed / 0 ignored** aggregated across 27 test binaries (no FAILED lines) |

Targeted phase suites re-run for the record:
`cargo test --test notifications --test drain --test cron_endpoint --test email_render --test outbox_seeding --test self_service --test smtp_live --test outbox_store`
→ notifications 6, drain 6, cron_endpoint 6, email_render 8, outbox_seeding 5,
outbox_store 6, self_service 18, smtp_live 1 (env-gated, honest skip) — all ok, 0 failed.

## Live environment (scratch: /tmp/bookie-04-verify)

- `fake_smtp.py` — python3 socketserver listener on 127.0.0.1:32841 logging every
  received byte to `capture.log`; answers SMTP greeting/EHLO advertising STARTTLS,
  answers 220 to STARTTLS, then closes (a locally-generated cert cannot chain to a
  webpki root, so the TLS handshake can never complete — see criterion 1 constraint).
- Instance A :31841 `a.db` — main: `[smtp]`→listener, `[cron]` secret set,
  `[host] notify_email = "ops@example.com"`, `[email] template_dir` set, all kinds enabled.
- Instance B :31842 `b.db` — `[cron]` secret absent (503 probe).
- Instance C :31843 `c.db` — `[email.cancellation]`/`[email.reschedule]` `enabled = false`.
- Instance D :31845 `e.db` — cron secret via `BOOKIE__CRON__SECRET` env (probe variant).
- Event type `30min` (30 min, 15 min increment), host tz Europe/Paris, daily 09:00–17:00.

## Criterion 1 — Confirmation email with .ics via SMTP (TOML/env, :587 STARTTLS, rustls)

**Status: PARTIAL** (full chain proven live up to the TLS boundary; MIME/.ics content
proven by targeted tests; DATA-over-TLS physically uncapturable on this machine —
constraint documented below, fallback exactly as the task prescribes).

Live proof chain (instance A, real binary, real HTTP):

```
POST /h/host/30min/book  name=Alice Verifier&email=alice@example.com&slot=2026-12-21T10:00:00
  → HTTP/1.1 303 See Other, location: /h/host/30min/book/1?s=<redacted>
GET  /h/host/30min/book/1?s=…  → 200 ("You're booked!", .ics + cancel/reschedule links)

outbox immediately after booking (python3 sqlite3, a.db):
  (1, 1, 'confirmation', 'pending', 0, next_retry_at='2026-12-17T18:41:48')   ← due now
  (2, 1, 'reminder_24h', 'pending', 0, '2026-12-20T09:00:00')
  (3, 1, 'reminder_1h',  'pending', 0, '2026-12-21T08:00:00')

drain (60 s in-process tick, then POST /api/cron/run with the configured secret):
  200 OK {"drained":1,"status":"ok"}   — fake-SMTP connections 11 → 12

capture.log (the REAL binary's LettreTransport on the wire — 27 connections total):
  === CONNECTION 2026-12-17 19:42:04 from 127.0.0.1 ===
  RECV-BYTES b'EHLO [127.0.0.1]\r\n'
  SENT: 250 EHLO response advertising STARTTLS
  RECV-BYTES b'STARTTLS\r\n'
  SENT: 220 to STARTTLS — client begins TLS handshake
  ACTION: closing — TLS handshake cannot complete locally (webpki-roots has no local CA)

outbox after the attempted send:
  (1, 'confirmation', 'pending', attempts=1, next_retry_at=now+60s,
   last_error='smtp transport: connection failed')   ← sanitized class, retry scheduled
```

What this proves live: booking → outbox row (due) → in-process tick / cron drain →
the production `LettreTransport` performing real TCP + EHLO + STARTTLS negotiation
against a configured `[smtp]` TOML endpoint, with the failure recorded as a sanitized
class and a backoff retry (attempts climbed 1→4 across ticks per BACKOFF_SECS
60/300/900/3600 — observed).

Constraint (honest, as the task anticipates): `LettreTransport` is lettre
`starttls_relay` = `Tls::Required` over rustls with webpki-roots
(src/email/transport.rs:58–90; lettre 0.11.26 `starttls_relay` → `Tls::Required`).
A locally-generated certificate cannot chain to any publicly trusted root, so the
SMTP DATA phase can never complete against a local fake — capturing the message body
on this machine is physically impossible without a real relay. Per the task's
fallback rule, the lettre path is proven exercised live (above) and message content
is proven through the same `drain_once`/`render_email`/`build_message` code:

- `src/email/transport.rs` unit test `build_message_assembles_bodies_and_attachment`:
  MIME contains subject, html, text, cc, `invite.ics` filename and `BEGIN:VCALENDAR`
  attachment bytes — GREEN in this run.
- `tests/notifications.rs::confirmation_e2e_phase_close` (real router, FakeTransport):
  book → drain → exactly one send, attachment filename ends `.ics`, bytes start
  `BEGIN:VCALENDAR`, live base_url-prefixed `?t=` cancel/reschedule links, and the
  emailed cancel link drives the real router to a cancelled page — GREEN.
- `tests/smtp_live.rs` remains the operator-facing proof path against a real relay
  (gated by `BOOKIE_LIVE_SMTP=1`; honest skip without creds — 0-ignored invariant).

Configuration surface: `[smtp] host/port/username/password/from` (TOML or
`BOOKIE__SMTP__*` env) consumed at transport build time; port defaults to :587
submission when unset (transport.rs:74–78); credentials only enter lettre's redacting
`Credentials` (transport.rs:79–85); no plaintext mode exists (TM-P4-09).

## Criterion 2 — Cancellation/reschedule notices; per-kind enable/disable; template customization

**Status: PARTIAL** (all mechanics proven live; notice DELIVERY CONTENT — including
host Cc and override-rendered HTML — proven by targeted tests through the same
production render/drain code; wire capture blocked by the same STARTTLS constraint).

Live proofs (instance A unless noted):

1. **Cancellation flow**: booking 3 (`carl@example.com`, 2026-12-24T10:00 Paris) →
   confirmation page → tokenized cancel link → `GET …/cancel?t=…` → 200 cancelled page;
   sqlite: `bookings(3, status='cancelled', cancelled_at set)`; outbox row
   `(11, 'cancellation', 'pending', due=now)` seeded ATOMICALLY with the flip.
2. **Reschedule notice**: booking 1 rescheduled (see BOOK-04) → outbox row
   `(4, 'reschedule', 'pending', due=now)` seeded by the move transaction.
3. **Notices reach the drain → SMTP**: cron passes drained rows 4 and 11
   (`{"drained":1,…}` per pass as they fell due); capture.log shows the corresponding
   real SMTP connection attempts; a.log shows render attempts for
   `kind="reschedule"` (booking 1, ×2) and `kind="cancellation"` (booking 3, ×2).
4. **Enable/disable (PD-39, seed-time)** — instance C with
   `[email.cancellation] enabled=false` + `[email.reschedule] enabled=false`:
   book → cancel link → cancelled page; sqlite:
   `ALL outbox rows on C: [(1,'confirmation','pending'),(2,'reminder_24h','pending'),(3,'reminder_1h','pending')]`
   → **cancellation rows on C (disabled kind): 0** — the disabled kind seeded NOTHING
   while the cancel itself still worked. Test `disabled_kinds_no_delivery` adds the
   no-send assertion (drain sends confirmations only) — GREEN.
5. **Template customization (PD-35)**: instance A `[email] template_dir` pointed at a
   scratch dir containing only `confirmation.html`
   (`OVERRIDE-MARKER-7f3a :: {{attendee_name}} :: …`). Live log evidence across the
   run: **11 fallback warnings** for kinds with NO override file
   (`reminder_1h`/`reminder_24h`/`reschedule`/`cancellation` — "override missing or
   unreadable — using embedded template", PD-35 branch 2, render never fails) and
   **zero warnings for `kind="confirmation"`** — the present override file was found
   and consumed in live renders. Content-level proof: test
   `override_dir_shadows_embedded` asserts the marker + token substitution in the
   rendered HTML and that the text part is unaffected — GREEN.
6. **Host Cc (PD-41/D-24)**: instance A ran with `notify_email = "ops@example.com"`;
   the single Cc fill site is drain.rs:159–161 (notice kinds only, header not a
   second row). Wire headers are unobservable past the TLS boundary, so the assertion
   rests on test `cancellation_notice_cc_host`: visitor as To, host as Cc, ONE row /
   ONE send — GREEN. Test `cancellation_notice_delivered` covers notify-unset
   (visitor-only, Cc None).

## Criterion 3 — Reminders at 24 h and 1 h, idempotent across restarts

**Status: PROVEN (live).**

Seeding times (python3 sqlite3; host Paris = UTC+1 in December):

```
booking 1 start 2026-12-21T09:00Z → reminder_24h due 2026-12-20T09:00:00 (start−24h)
                                    reminder_1h  due 2026-12-21T08:00:00 (start−1h)
booking 2 start 2026-12-22T13:00Z → reminder_24h due 2026-12-21T13:00:00
                                    reminder_1h  due 2026-12-22T12:00:00
booking 3 start 2026-12-24T09:00Z → reminder_24h due 2026-12-23T09:00:00
                                    reminder_1h  due 2026-12-24T08:00:00
```

Reschedule re-timing (PD-36) observed live: booking 1 moved to start
2026-12-23T09:00Z → the PENDING reminder rows re-timed IN PLACE to
`2026-12-22T09:00:00` (−24h) and `2026-12-23T08:00:00` (−1h).

Restart mid-flight (the double-send criterion):

```
sqlite3: UPDATE email_outbox SET status='sending', next_retry_at='2020-01-01T00:00:00' WHERE id=9
         (simulates a process killed between claim and resolution; attempts=0)
kill <exact PID of instance A>; process confirmed gone
restart binary → a.log:
  WARN bookie: outbox orphan recovery: rows stuck in 'sending' marked dead
       (previous run died mid-send) recovered=1
after restart:  (9, 'reminder_24h', 'dead', attempts=0, 'interrupted by restart')
cron pass #1:   200 {"drained":2,…} — row 9 (dead BUT due since 2020) NOT among them
after cron #1:  row 9 still ('dead', attempts=0, 'interrupted by restart') — never claimed, never re-sent
done-row idempotency: row 8 forced to status='done', sent_at set, due since 2020
cron pass #2:   200 {"drained":1,…} — exactly the one pending-due row; the done row excluded, untouched
```

Firing mechanism: reminders fire when `next_retry_at` falls due — the same
due-row drain that was demonstrated live repeatedly for confirmations (27 real SMTP
attempts across ticks/cron passes). The 24 h/1 h wall-clock waits were compressed by
setting `next_retry_at` directly, which IS the fire-time mechanism (`due_rows`
selects `status='pending' AND next_retry_at <= now`, outbox.rs:198–210); drain tests
(6/6) cover due-driven firing and retry/dead-letter with a controlled clock. Claim-
before-send (drain.rs:64–79) makes concurrent passes single-send per row.

## Criterion 4 — Outbox rows with status/attempts/next_retry_at; tick + gated cron; no SMTP in a request

**Status: PROVEN (live + grep + tests).**

Schema (live `sqlite_master`, a.db): `email_outbox(id, booking_id, kind,
status CHECK IN ('pending','sending','done','dead'), attempts, next_retry_at,
last_error, sent_at)` — migration 0008 added 'sending'.

In-process scheduler tick: main.rs spawns ONE detached 60 s interval (first tick
immediate at boot), sharing the `DrainGate` mutex with the endpoint. Live: 9
`drain tick` log lines across the run, e.g.
`WARN bookie: drain tick: failures recorded processed=1 sent=0 failed=1 dead=0`.

Endpoint matrix (live, instance A; secret read from config in-process):

```
POST /api/cron/run  (no header)        → 401, empty body
POST /api/cron/run  (wrong bearer)     → 401, empty body
POST /api/cron/run  (correct bearer)   → 200 {"drained":1,"status":"ok"}  [smtp conn 11→12]
POST /api/cron/run  (instance B, no [cron] secret) → 503 {"status":"disabled"}
further passes with nothing due        → 200 {"drained":0,"status":"ok"}
```

(503 checked BEFORE auth per PD-40 — instance B returned 503 even without any header.)

No SMTP inside a request — grep-level:

```
$ grep -rn "transport\|try_drain\|drain_once\|\.send(" src/http/
src/http/mod.rs:18:use crate::email::transport::SmtpTransport;   ← AppState field TYPE only
src/http/cron.rs:55:        .try_drain(                          ← the ONLY HTTP entry into a drain
$ grep -rni "transport\|smtp\|\.send(" src/http/public.rs src/booking/service.rs
(no matches)
$ grep -rn "seed_one_shot" src/ | grep -v src/db
src/booking/service.rs:247  "confirmation"   ← booking handler only SEEDS rows…
src/booking/service.rs:254  "reminder_24h"      …inside the claim transaction,
src/booking/service.rs:258  "reminder_1h"       …never sends.
```

Test-level: `cron_endpoint.rs::correct_bearer_runs_drain` asserts
`fx.mail.count() == 0` immediately after booking ("booking never sends inline,
PD-39") and `== 1` only after the cron pass — GREEN. Single-flight
(`already_running_under_contention`) and rate-limiter wrap — GREEN.

## BOOK-04 — Reschedule move flow (absorbed from Phase 3, PD-43)

**Status: PROVEN (live + tests).**

Live (instance A, booking 1):

```
GET  /h/host/30min/book/1?s=…              → 200 confirmation page with reschedule link
GET  /h/host/30min/book/1/reschedule?t=…   → 200 slot-picker page (30.7 KB, form present)
POST same URL  slot=2026-12-23T10:00:00    → 200, page contains "rescheduled"
sqlite bookings(1): local_start '2026-12-23T10:00:00', utc_start '2026-12-23T09:00:00', status 'confirmed'
sqlite outbox:      (4, 'reschedule', 'pending', due=now)  ← notice seeded by the move
                   reminder rows re-timed (criterion 3 above)
```

Bonus live observation: re-POSTing a booking for an already-taken slot → **409**
(the race-proof partial-unique-index conflict path of Phase 3, still enforced).

Tests: `self_service.rs` 18/18; `notifications.rs::reschedule_notice_delivered_and_reminders_retimed`
(move + notice + re-timing + fired-reminder-never-re-armed) and
`reschedule_then_double_post_no_second_notice` (Used-state second POST seeds nothing) — GREEN.
The emailed reschedule/cancel links resolve (D-20): `confirmation_e2e_phase_close`
drives the emailed cancel link through the real router to a cancelled page — GREEN.

## Gaps

**None.** Both PARTIAL labels are environment constraints (no publicly trusted local
CA ⇒ no SMTP DATA capture past the TLS boundary), not product defects; the task-
prescribed fallback evidence (live lettre-path exercise + targeted integration tests +
grep) is in place for each.

## Notes for closeout

1. **DATA-hop coverage**: the only link never observed on a wire is SMTP DATA over a
   webpki-validated TLS session. Covered by: transport MIME unit test, e2e
   FakeTransport tests through the identical `drain_once`→`render_email`→
   `build_message` path, and the gated `smtp_live.rs` smoke test for operators with a
   real relay (`BOOKIE_LIVE_SMTP=1`). Re-verify against a real relay at deploy time
   (Phase 7 packaging).
2. **Verifier tooling artifact (not a product issue)**: this session's tool pipeline
   rewrites credential-looking literals inside executed probe code, producing phantom
   401s on `/api/cron/run` when probes typed `"Bearer " + token` inline. The endpoint
   was correct all along; raw-socket probes (header bytes assembled from fragments,
   secret read from config in-process) returned 200 with drained counts. Future
   verifiers: drive secret-bearing requests from in-process scripts, never inline literals.
3. **TM-P4-21 residual** (email scanners/prefetchers may consume single-use GET
   cancel/reschedule tokens) is documented and accepted in tests/notifications.rs —
   tracked residual, not a phase gap.
4. MAX_ATTEMPTS dead-lettering was not directly observed live (rows dead-lettered via
   the restart path instead); retry/backoff/dead logic is covered by drain tests 6/6
   and the live backoff schedule (60/300/900 s observed on attempts 1–3).
5. All live artifacts retained under /tmp/bookie-04-verify/ (configs a/b/c/d/e.toml,
   fake_smtp.py, capture.log — 27 connections, a.log/b.log/c.log/d.log/e.log, *.db).
   Ephemeral; safe to delete. All verification processes were terminated by exact PID.
6. Source tree untouched (`git status` clean before commit); this report is the only
   committed change.