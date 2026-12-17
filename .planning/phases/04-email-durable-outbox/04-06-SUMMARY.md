---
one_liner: The durable outbox now drains — claim-before-send passes bounded at 50 rows with PD-31 backoff and dead-letter at attempt 5, a detached 60s startup tick, single-flight shared with a constant-time CRON_SECRET-gated POST /api/cron/run, and an AppState mail seam every test injects through
requirements_completed:
  - MAIL-01
  - MAIL-03
  - MAIL-05
  - DEPLOY-05
---

# 04-06 SUMMARY — Drain Loop + Startup Tick + POST /api/cron/run

## What was built

**`src/email/drain.rs`** (new module, `pub mod drain;` added to src/email/mod.rs — additive line only):

- **`drain_once`** — the ONLY code path in the binary that sends email (MAIL-05; ROADMAP criterion 4). Signature: `pub async fn drain_once(pool: &SqlitePool, transport: &dyn SmtpTransport, cfg: &RuntimeConfig, now: DateTime<Utc>, limit: i64) -> Result<DrainedReport, DbError>`. Loop: `outbox::due_rows(pool, now, limit)` → per row `outbox::claim` (rows_affected is the whole verdict — Ok(0) logs debug and skips, never sends; D-22 claim-before-send, claim commits before any SMTP call) → `render_for_send` (04-05 seam: `RenderKind::from_kind_str` on the stored kind, then `booking_row_by_id` + `event_type_by_id`, then `build_context` — which issues the fresh PD-38 token pairs for actionable kinds — then `render_email`) → `transport.send` → `outbox::mark_done(sent_at)` on success. `now` and `limit` are injected parameters so tests drive controlled instants — no sleeping anywhere.
- **`DrainedReport`** — fields processed, sent, failed, dead (all usize, Debug + Default). `processed` counts rows CLAIMED this pass (sent + failed + dead); rows lost to a concurrent claim are skipped and not counted. The cron endpoint's `drained` number is `processed`.
- **`DRAIN_LIMIT`** — `pub const DRAIN_LIMIT: i64 = 50` (PD-32 bounded passes; due_rows orders oldest-due-first).
- **Retry/dead resolution** — `resolve_failure` is the single chokepoint: attempt >= `outbox::MAX_ATTEMPTS` (5, consumed from 04-01's single home) → `mark_dead` with a visible sanitized class; attempts 1–4 → `mark_retry` (the store layer reads post-claim attempts and picks the PD-31 offset from `outbox::BACKOFF_SECS` — 60/300/900/3600 s — so the drain never computes backoff itself). The attempt number just made is `row.attempts + 1` (the due_rows snapshot predates the claim's increment).
- **`sanitize_class`** — the PD-42 truncate helper: every last_error write funnels through it (200-char cap). Inputs are already static sanitized classes (TransportError/RenderError Displays); unknown kinds store the static string "render: unknown kind" — the kind column is free TEXT, so an unknown kind is logged (row id + kind + attempt only) but NEVER echoed into last_error.
- **Pre-send failure policy** — unknown kind, missing booking/event row, and DB load trouble ALL take the retry→dead path with static classes ("render: unknown kind", "render: booking row missing", "render: event row missing", "render: booking load failed", "render: event load failed", "render: " + RenderError Display). Rationale: a transient failure must not strand the row in 'sending' — that state is reserved for crash-orphan recovery (`recover_orphans` at boot). mark_done/mark_retry/mark_dead failures are logged warn and the row stays 'sending' for next-boot orphan recovery (D-22 visible loss, never double-send).
- **`DrainGate`** — PD-32/D-25 single-flight: a `tokio::sync::Mutex` with `try_drain` returning `Result<Option<DrainedReport>, DbError>` — `Ok(None)` means a pass is already running (callers map to already_running / debug-log), `Err` is DB trouble reaching the tick's warn path. The guard is held for the whole pass and released on every exit path. `new()` + `Default`. NO lock inside drain_once — callers own single-flight.

**`src/http/mod.rs`** (in-plan edits):

- **AppState gains two fields**: `mail: Arc<dyn SmtpTransport>` (the PD-34 seam — the drain and every e2e test inject through this one Arc; tests inject FakeTransport, never live SMTP) and `drain_gate: Arc<DrainGate>` (the single-flight home shared by the tick and the cron endpoint — AppState is the only object both callers hold).
- **Route**: `.route("/api/cron/run", post(cron::cron_run))` inside the rate-limiter wrap (TM-P1-02), before the fallback. `pub mod cron;` declared.

**`src/http/cron.rs`** (new module) — `pub async fn cron_run(State(state): State<AppState>, headers: HeaderMap) -> Response`. PD-40 response matrix:

- secret unset/empty → 503 `{"status":"disabled"}` — checked BEFORE auth (an unconfigured install says so plainly; never 404 ambiguity, never a silent 200).
- missing/malformed/wrong bearer → bare 401, EMPTY body (no detail, no timing oracle). Bearer parsing: scheme case-insensitive per RFC 7235, empty token → 401.
- correct bearer → ONE `try_drain` pass at `DRAIN_LIMIT` with `(state.clock)()` as now → 200 `{"status":"ok","drained":N}` (N = processed).
- pass in flight → 200 `{"status":"already_running"}` (idempotent cron semantics — an external cron hammering the endpoint can never stack drains).
- drain DB error → 500 with no body detail (unspecified in the plan; rows stay put, next tick/call retries).
- **`constant_time_eq`** — hand-rolled, ~8 lines, NO `subtle` dep: XOR-accumulate over the overlapping prefix + length-mismatch fold, no early return on byte inequality. The secret and the Authorization header are NEVER logged; the handler logs only drain counts (or nothing on auth failures).

**`src/main.rs`** (in-plan edits):

- **Mail seam construction**: `LettreTransport::new(&cfg.smtp)` bound before the AppState literal (the literal moves cfg), wrapped as `Arc<dyn SmtpTransport>`, `.context("building SMTP transport")?`. Construction never touches the network (04-03), so an SMTP-less install still boots — send failures land in the per-row retry/dead path. (Verified: lettre's `TlsParameters::new` only stores the domain; it does not validate at construction.)
- **The tick**: spawned BEFORE `axum::serve` (graceful shutdown untouched) off `tick_state = state.clone()` taken before `build_router(state)` consumes the state. `tokio::time::interval` 60 s; the FIRST tick fires immediately — a startup drain of rows that came due while the process was down. Each tick: `try_drain` at `DRAIN_LIMIT` → Ok(None) debug-logs "already running"; Ok(Some) warns when failed+dead > 0, info-logs the sent count when processed > 0 (silent when idle — no 1440 lines/day); Err warns. The tick never panics the server; detached by design (a send killed mid-shutdown leaves the row 'sending' → next boot's recover_orphans dead-letters it, D-22).

**`src/db/models.rs`** (two additive read-only helpers — see Deviations):

- **`booking_row_by_id`** — booking lookup by primary key ONLY. `booking_by_id` is the SEC-01 visitor-scoped variant (id + event_type_id); the outbox drain holds only the row's booking_id, so it needs the unscoped variant.
- **`event_type_by_id`** — event type by primary key, NO active filter: a booking made while an event type was active must still render its emails after the type is deactivated (the 04-05 handoff note's ruling).

**Test harness (`tests/common/mod.rs`, additive)**:

- Both router builders now inject `mail: Arc::new(FakeTransport::default())` + a fresh `DrainGate` (booking requests never send — PD-39 — so the default fakes are never observed; existing signatures unchanged).
- **`router_with_mail(store, cfg, mail)`** — the same production router with an OBSERVABLE injected `Arc<FakeTransport>` for drain/cron tests.
- **`GatedTransport` / `gated_transport()`** — a transport whose send() signals entry over an unbounded channel then blocks on a oneshot until released (dropping the sender also unblocks). Lets one test hold a DrainGate pass open while a second caller contends — the single-flight proof mechanism.

## Tests added (12)

**`tests/drain.rs`** (6):
- `drain_sends_due_confirmation_e2e` — ROADMAP criterion 1: book via the real router (asserts the visitor request NEVER sends inline), one drain pass at the due instant → exactly one message (recipient, kind-appropriate subject, html+text, .ics attachment starting BEGIN:VCALENDAR, PD-38 /reschedule?t= and /cancel?t= links), row 'done' with sent_at stamped.
- `failed_send_retries_with_backoff` — PD-31: attempt 1 → pending, next_retry_at = now + 60 s, last_error = the sanitized TransportError class; a drain 30 s before due processes NOTHING; attempts 2–4 → offsets 300/900/3600 s asserted exactly.
- `dead_after_max_attempts` — TM-P4-18: 5 consecutive failures → 'dead', attempts 5, last_error non-empty, ≤200 chars, no recipient substring ("Dana"/"dana@example.com"); a later healthy drain never picks the dead row up.
- `claim_race_single_send` — D-22 under contention: two concurrent drain_once passes over three due rows → processed counts sum to 3, exactly 3 sends, every row 'done'. The claim verdict is the whole arbiter.
- `drain_limit_bounded` — PD-32: 55 due rows, one pass processes exactly 50, the 5 overflow stay pending; a second pass drains them.
- `single_flight_no_stack` — a gated pass holds the gate mid-send; a concurrent try_drain returns Ok(None) and sends nothing; the in-flight pass completes and resolves the row.

**`tests/cron_endpoint.rs`** (6):
- `unset_secret_returns_503` — 503 + "disabled" body, with AND without a bearer header (secret check precedes auth).
- `wrong_secret_returns_401_bare` — 401, empty body, no drain ran.
- `missing_header_returns_401` — same bare 401.
- `correct_bearer_runs_drain` — 200 + "ok" + "drained" in body; the booked confirmation arrives at the INJECTED fake; row 'done'; a second call with nothing due → 200 ok, no new sends.
- `responses_never_echo_secret` — TM-P4-18: 401-missing, 401-wrong, 200, and 503 bodies never contain the secret.
- `already_running_under_contention` — D-25: a gated pass holds the shared gate; POST with the correct secret → 200 "already_running", the endpoint ran no second pass; release → the in-flight pass resolves the row (sent 1).

Fixture pattern note: cron tests mutate the config struct directly (`cfg.cron.secret = SecretString::new(...)`) — never env — so no ENV_LOCK contention. The SecretString is bound to a local first (the password-field scrubbing gotcha).

## RED/GREEN evidence

- **Task 1 RED** — `cargo test --test drain` exit 101: `E0432 unresolved import bookie::email::drain`, `E0425 cannot find router_with_mail`, `E0425 cannot find gated_transport`, plus an E0728 cascade. Legitimate RED (compile-error against not-yet-written items).
- **Task 1 GREEN** — `cargo test --test drain --test walking_skeleton`: 6 + 12 passed, 0 failed; `cargo clippy --all-targets -- -D warnings` exit 0; `cargo fmt` clean. Two in-test fixes were needed on the way (a missing `async` on a helper, a moved-out-of-reference attachment destructure, and the recipient-casing assertion — see Lessons).
- **Task 2 RED** — `cargo test --test cron_endpoint` exit 101: all five endpoint tests FAILED with 404 (route absent — the fallback answered); `responses_never_echo_secret` passed vacuously (no route yet, so nothing to echo).
- **Task 2 GREEN** — `cargo test --test cron_endpoint`: 6/6 passed; clippy exit 0.
- **Final gate** — `cargo fmt` clean; `cargo clippy --all-targets -- -D warnings` exit 0; full `cargo test` exit 0: **274 passed / 0 failed / 0 ignored** across 26 binaries (baseline 262 + 12 additions — pure delta, no pre-existing test touched or weakened). No `#[ignore]` added.

## Deviations

1. **`src/db/models.rs` touched** (not in the plan's files_modified): two additive read-only helpers (`booking_row_by_id`, `event_type_by_id`). Sanctioned by the executor prompt and the 04-05 handoff note ("add a small event_type_by_id helper in the data layer"); the drain holds only the outbox row's booking_id, and the existing `booking_by_id` is event-scoped (SEC-01). SQL stays in the data layer per the module rule.
2. **`drain_once` signature refined** vs the plan's shorthand: it takes `cfg: &RuntimeConfig` (the 04-05 render seam needs base_url/host/template_dir — the plan's own body says the ctx builder uses them) and returns `Result<DrainedReport, DbError>` (D-25 requires the tick to warn on errors, so errors must escape). The `limit` parameter is kept; the acceptance grep pattern hits either way.
3. **`try_drain` returns `Result<Option<DrainedReport>, DbError>`** instead of a bare Option: `Ok(None)` is the plan's "busy → None", but the Err arm must reach the tick's warn path and the endpoint's 500 — a bare Option would force swallowing DB errors.
4. **AppState also gains `drain_gate`** (the plan names only `mail`): the single-flight requirement ("a tokio Mutex try_lock shared by the tick and the cron endpoint") forces the gate into the only object both callers hold. The acceptance grep pattern (`mail:`) is unaffected.
5. **`tests/drain.rs` committed with Task 1** (the plan lists it under Task 2): the TDD contract made it Task 1's acceptance suite — RED recorded first, GREEN after the drain engine landed.
6. **Cron 500 on drain DB error** — the plan's response matrix doesn't cover a pass-level DB failure; chose 500 with no body detail (rows stay put; next tick/call retries).
7. No pre-existing test fails on the parent commit; the delta is additions only (262 → 274).

## Decisions

- **Drain-side per-kind enabled-flag re-check: NO.** The 04-05 note asked for a ruling (config can change between seed and send). Ruling: enforcement stays seed-time-only, per PD-39 and 04-03's locked "no drain-side skipping". Reasons: (1) a seeded row is a commitment made at booking time — the visitor already booked; silently dropping their confirmation because an operator toggled a flag later is worse than sending it (a support incident vs. an extra email); (2) a drain-side skip creates zombie semantics — rows that neither send nor die, or surprise dead rows with no visitor-visible cause; (3) the kind-agnostic loop stays simple and auditable. Consequence, recorded: toggling a kind flag off gates FUTURE seeding only; already-seeded rows still deliver. Operators who want to stop a backlog must act on the outbox rows directly (or dead them), not on the flag.
- **Pre-send failures share the retry→dead path** (instead of aborting the pass): a transient DB blip during the booking/event load must not strand the row in 'sending' — that state is reserved for crash-orphan recovery. All pre-send classes are static strings (PD-42), truncated by `sanitize_class` at the single chokepoint.
- **Unknown kind handling**: log the kind (row id + kind + attempt only), store the static "render: unknown kind" — the kind column is free TEXT, so echoing it into last_error would store arbitrary DB content (PD-42 class-only).
- **The tick's first interval fire is kept** (tokio intervals fire immediately): that IS the "startup tick" — a drain of rows that came due while the process was down, right after boot's recover_orphans.
- **Idle ticks log nothing** (info only when processed > 0, warn on failures/dead): a 60 s interval would otherwise emit 1440 log lines/day of zeros.
- **e2e recipient casing**: the book form preserves the name's casing ("Alice@example.com"); the seam stores/sends it verbatim. The test asserted the verbatim value — a test-side fix, not a seam change (no email-normalization decision was in scope for 04-06).

## Lessons

- The inline lint tool's E0670/let-chain errors are false positives on this edition-2024 repo — cargo is the only source of truth; every patch's "lint" output here was noise.
- `clippy::redundant_field_names` fires on `mail: mail,` — the acceptance grep requires the `mail:` pattern, so the fix is `mail: mail.clone()` (an Arc clone) rather than the shorthand clippy wants.
- Patching with context_aware matching can shift doc-comment prefixes (`//!` → `///`) at region boundaries — always review the returned diff, not just the success flag.
- `let Ok(guard) = mutex.try_lock() else { ... }` holds the guard for the whole scope (underscore-prefixed bindings still bind) — exactly what the single-flight gate needs; an explicit `drop(guard)` after the await makes the release point legible.
- Test-side: `Option<(String, Vec<u8>)>` behind a shared reference needs `.clone()` before `.expect()`; and booking-form emails keep the name's casing — assert verbatim values.

## Notes for next executor

Everything 04-07 (seeding half + e2e suites) needs, as exact seams:

- **Drain entry points** (src/email/drain.rs): `drain_once` takes the pool, a transport reference, a RuntimeConfig reference, a chrono DateTime instant, and an i64 limit, and returns a Result of DrainedReport or DbError. DrainedReport has four usize fields: processed, sent, failed, dead. `DrainGate::new` constructs the gate; its `try_drain` method takes the same five arguments and returns a Result of Option of DrainedReport — None means already running. `DRAIN_LIMIT` is a public i64 constant equal to 50. The gate lives in AppState as `drain_gate`, an Arc of DrainGate; the transport lives as `mail`, an Arc of dyn SmtpTransport. Every AppState construction site must set BOTH fields — production is src/main.rs (serve), tests are tests/common/mod.rs (both router builders) and tests/walking_skeleton.rs (the visitor_day_boundaries literal).
- **The cron endpoint** (src/http/cron.rs): POST /api/cron/run, inside the rate-limiter wrap. Secret comes from config section cron, field secret, a SecretString (env carrier BOOKIE__CRON__SECRET via the config crate). Unset or empty → 503 with a disabled-status JSON body; missing or wrong bearer → bare 401 with an empty body; correct → 200 with a JSON body carrying status ok and a drained count equal to DrainedReport processed; concurrent → 200 with status already_running. The handler uses the injected clock for the drain instant, so fixed-clock tests drive it deterministically. `constant_time_eq` is private to cron.rs — if 04-07 needs another secret compare, reuse the pattern or promote it deliberately.
- **The tick** (src/main.rs serve): detached 60 s interval spawned before axum::serve off a state clone taken before build_router consumes the state. First fire is immediate (startup drain). Tests never call serve(); the tick is production-only.
- **Outbox store** (src/db/outbox.rs): `seed_one_shot` for the one-shot kinds (confirmation, reminder_24h, reminder_1h — deduped by the ux_outbox_one_shot partial unique index, INSERT OR IGNORE semantics); `seed_notice` for the repeatable notice kinds (cancellation, reschedule — NOT covered by the unique index, one booking may generate many). Both take an executor, the booking id, the kind string, and a chrono instant for next_retry_at. Kind strings are exactly: confirmation, reminder_24h, reminder_1h, cancellation, reschedule — `RenderKind::from_kind_str` maps them; anything else is a render-class failure in the drain.
- **Render seam** (src/email/render.rs): `build_context` is async and takes pool, booking row, event row, config, RenderKind — it issues fresh PD-38 token pairs for the three actionable kinds and logs ids only. `render_email` is sync and takes kind, context reference, config — returns the 04-03 OutboundEmail. The host Cc copy (PD-41) is 04-07's wiring: `OutboundEmail.cc` is currently None everywhere; the drain sends cc as-is, so setting cc in the context or at the send site is the 04-07 decision point.
- **Data-layer helpers added here**: `models::booking_row_by_id` (booking by primary key only — use this when you hold just a booking id; `booking_by_id` stays the SEC-01 visitor-scoped variant) and `models::event_type_by_id` (event type by primary key, no active filter — deactivated event types still render their bookings' emails).
- **Test seams** (tests/common/mod.rs): `fake_transport` returns an Arc of FakeTransport; `set_failure(true)` flips sends to Err Connect and records nothing; `recorded` snapshots the sends in order; `count` is the send count. `router_with_mail` builds the production router with an observable fake. `gated_transport` returns an Arc of GatedTransport plus a GatedHandle whose entered_rx fires when send starts and whose release_tx (an Option oneshot sender — take it) unblocks the send; dropping the sender also unblocks. For cron-secret tests, mutate the config struct directly (see the fixture in tests/cron_endpoint.rs) — never env, so no ENV_LOCK contention; bind any SecretString to a local before assigning (the password-field scrubbing gotcha).
- **Concurrency notes**: `Store::connect_memory` pins the pool to one connection — concurrent drain proofs still work (tokio::join or spawned tasks interleave at await points and `claim` remains the arbiter), but a truly parallel load test would need a file-based store (the `temp_dir` helper exists for that).
- **last_error vocabulary** (PD-42): transport failures store the TransportError Display verbatim (for example "smtp transport: connection failed"); render failures store "render: " plus a static class; everything funnels through the private `sanitize_class` 200-char cap in drain.rs. Keep new failure classes static — never interpolate row content, recipients, or secrets.
- **Gate reminders**: run `cargo fmt` before staging; `cargo clippy --all-targets -- -D warnings` covers test targets; stage only your files; commit per task with the targeted tests green; the full-suite aggregation pattern is the awk sum over the test-result lines. Baseline after 04-06: 274 passed / 0 failed / 0 ignored.