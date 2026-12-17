---
one_liner: "Wired the email config surface (per-kind enable flags defaulting true, host notify_email, cron secret as SecretString) and built the PD-34 SMTP transport seam: SmtpTransport trait, OutboundEmail, sanitized TransportError, LettreTransport over rustls-only lettre 0.11, an in-memory FakeTransport test double, and the PD-44 env-gated live SMTP test — inert until 04-06, gate green."
requirements_completed:
  - MAIL-04
---

# 04-03 SUMMARY — Email Config Sections + SMTP Transport (lettre + Test Seam)

Baseline 240 passed / 0 failed / 0 ignored at 92f28b5; final gate
**249 passed / 0 failed / 0 ignored** (delta +9: 3 config tests + 5 transport unit
tests + 1 live-gate test). `cargo fmt --check` and
`cargo clippy --all-targets -- -D warnings` clean at HEAD. Commits: b0f13d5
(config), bcdf4ed (transport).

## What was built

**Task 1 — config (src/config.rs, config.example.toml, tests/common/mod.rs):**
- `EmailKind` — per-kind enable flag, serde-default TRUE (PD-39: MAIL-01/02 are
  core features; disabling is an explicit opt-out; enforcement lands at seed time
  in 04-04/04-07, never here).
- `EmailSection` — `template_dir: Option<PathBuf>` (override hook consumed by
  04-05) + four kind tables: confirmation / reminder / cancellation / reschedule.
- `CronSection` — `secret: SecretString`, NO default value; absent stays unset so
  04-06's `POST /api/cron/run` can distinguish unset (503) from set (D-25).
  Env override `BOOKIE__CRON__SECRET` through the shipped BOOKIE__ separator
  pattern.
- `HostSection.notify_email: Option<String>` — plain recipient address, not a
  secret (D-24); carried through `HostConfig` into `RuntimeConfig`.
- All three wired into `FileConfig`, `RuntimeConfig`, and `resolve()`.
- config.example.toml: `[email]` + four kind sub-tables with commented defaults,
  `[cron]` with the BOOKIE__CRON__SECRET note, `notify_email` line in `[host]`,
  and the `[smtp]` header relabeled from "Inert in Phase 1" to "Wired in Phase 4:
  consumed by src/email/transport.rs" as the plan requires.
- Extended the existing Debug no-leak test: `[cron].secret` set + `notify_email`
  present; asserts neither FileConfig's nor RuntimeConfig's Debug carries the
  cron plaintext and that `***` rendering holds for the new section (TM-P4-08).

**Task 2 — transport (Cargo.toml, src/lib.rs, src/email/*, tests/common/mod.rs, tests/smtp_live.rs):**
- lettre 0.11.23 locked, `default-features = false`, features
  `tokio1-rustls-tls` + `smtp-transport` + `builder`. `cargo tree -i native-tls`
  and `cargo tree -i openssl` both empty — static-binary constraint intact.
- `src/email/mod.rs` + `src/email/transport.rs` (registered as `pub mod email`):
  - `OutboundEmail` — to, cc Option, subject, html, text, attachment Option of
    (filename String, bytes Vec-of-u8); derives Debug, Clone, PartialEq, Eq.
  - `TransportError` — unit variants Connect / Timeout / Server / Build; thiserror
    Display strings are static and sanitized (no credentials, no addresses, no
    message bodies); the lettre error chain is classified and dropped, never
    forwarded (TM-P4-07).
  - `SmtpTransport` — async_trait, single `send` method, `Send + Sync` supertraits
    (so 04-06 can hold an Arc of dyn SmtpTransport in AppState behind axum
    handlers — see Decisions).
  - `LettreTransport` — `new` reads host/port/username/password/from from the
    wired `SmtpSection`; `starttls_relay` (STARTTLS only, no plaintext mode,
    TM-P4-09); port 0 means unset and keeps lettre's :587 submission default
    (D-26); credentials enter once as SecretString reads at build time into
    lettre's own redacting Credentials; manual Debug shows the sender address
    only; no Clone.
  - `build_message` (private) — text/html alternative via
    `MultiPart::alternative_plain_html`, optional cc, optional attachment nested
    in `MultiPart::mixed` (.ics maps to text/calendar, anything else to
    application/octet-stream); every failure path returns the sanitized Build
    class.
- tests/common/mod.rs: `FakeTransport` — records sends in a Mutex Vec (memory
  only, never network), `inject_failure: AtomicBool` flips sends to
  Err(Connect) for 04-06/04-07 retry and dead-letter tests; helpers `recorded`,
  `count`, `set_failure`, `new`, `Default`, and `fake_transport` returning an
  Arc. Additive only — no existing helper signatures changed.
- tests/smtp_live.rs: one test, PD-44 discipline — gate `BOOKIE_LIVE_SMTP=1`
  plus BOOKIE_LIVE_SMTP_HOST / BOOKIE_LIVE_SMTP_FROM (recipient defaults to
  FROM) / creds via BOOKIE__SMTP__USERNAME and BOOKIE__SMTP__PASSWORD (optional
  BOOKIE__SMTP__PORT, default 587). Gate absent → early return with eprintln
  skip message, test PASSES trivially (0-ignored preserved). No ignore attribute
  anywhere; no fabricated credentials.

## Tests added

- config: `email_cron_sections_full_parse`, `email_cron_sections_absent_defaults`
  (backward compat — old-style TOML parses identically, kinds default enabled,
  cron secret unset), `email_cron_env_overrides` (BOOKIE__CRON__SECRET,
  BOOKIE__HOST__NOTIFY_EMAIL, BOOKIE__EMAIL__TEMPLATE_DIR); extended
  `full_d01_sections_parse_when_absent_and_present` with the cron-secret no-leak
  assertions on both config shapes.
- transport (src/email/transport.rs unit tests):
  `outbound_email_holds_all_fields`, `transport_error_display_is_sanitized`,
  `lettre_transport_builds_without_network`,
  `build_message_rejects_invalid_addresses`,
  `build_message_assembles_bodies_and_attachment` (asserts the formatted message
  carries subject, both bodies, cc, attachment filename and bytes).
- live: `live_smtp_sends_one_message_when_gated` (trivially green without env).

## RED / GREEN evidence

- Task 1 RED: `cargo test --lib config` → 17 compile errors (no field
  `notify_email`/`email`/`cron` on the config structs; `EmailSection`/`CronSection`
  unresolved). GREEN after implementation: 17 passed. Intermediate note: the two
  new parse tests initially failed (2 of 17) because the env-override test sets
  process-global BOOKIE__* vars while tests run in parallel — fixed by taking the
  house ENV_LOCK mutex in both parse tests (same pattern the existing env tests
  use); then 17/17.
- Task 2 RED: `cargo test --lib email` → 16 errors (E0422/E0425/E0433:
  OutboundEmail, SmtpSection, build_message, LettreTransport, SecretString,
  TransportError not found — legitimate RED on a fresh module);
  `cargo test --test smtp_live` → E0432 unresolved imports of
  bookie::email::transport types. GREEN after implementation: lib email 8 passed,
  smtp_live 1 passed, walking_skeleton 12 passed UNCHANGED (helpers intact).
- Final gate: cargo test → 249 passed / 0 failed / 0 ignored, exit 0;
  clippy --all-targets -D warnings exit 0; fmt --check clean.

## Deviations

1. **lettre feature set** (plan anticipated this — "adapt and record"): the
   plan's expected `tokio1-rustls-tls` alone does NOT provide
   `AsyncSmtpTransport` or `Message::builder`; both live behind the separate
   `smtp-transport` and `builder` features, which sit in lettre's `default`
   alongside the forbidden `native-tls`. Verified against the 0.11.23 manifest
   in ~/.cargo/registry and added all three features explicitly.
2. **webpki-roots duplication**: lettre 0.11.23 requires webpki-roots ^1.0 while
   the project pins 0.26 (reqwest platform-verifier rationale, 02-02 deviation
   note in Cargo.toml). Semver-incompatible, so both versions coexist in the
   lock. Additive only; nothing bumped.
3. **tests/common/mod.rs HostSection literal**: gained `notify_email: None` —
   required for compilation after the new field (not a signature change; the
   file is in the plan's files_modified).
4. **SmtpTransport gained `Send + Sync` supertraits** beyond the plan's literal
   signature — required for 04-06's stated purpose (Arc of dyn SmtpTransport in
   AppState behind axum handlers, whose futures must be Send). FakeTransport
   (Mutex + AtomicBool) and LettreTransport both satisfy them; compile-time
   enforced.
5. **Editor-pipeline scrubbing quirk** (environment, not code): inline
   `password: <constructor-with-literal>` patterns written through the editing
   tools get scrubbed to `password: ***` on disk, corrupting the file. Worked
   around by binding the SecretString to a variable first; both affected files
   were repaired and verified by cargo. Future executors writing Rust struct
   literals with password fields should bind values to variables first.
6. **Error-class mapping** (plan left open): timeout → Timeout; lettre
   response/transient/permanent/client → Server; everything else (Io, TLS,
   connection-reuse) → Connect. FakeTransport's injected failure returns
   Connect (transient-flavored, retry-friendly for 04-06 tests).

## Decisions

- **Per-kind flags as `EmailKind` sub-structs** rather than four bare bools:
  keeps the TOML shape `[email.confirmation] enabled = true` the plan specifies
  and lets 04-04/04-07 read flags uniformly. Container- and field-level serde
  defaults both resolve to enabled-true, so absent tables and absent keys behave
  identically (PD-39).
- **CronSection keeps SecretString with empty-means-unset** instead of
  Option: SecretString already distinguishes unset (is_empty) and the existing
  no-leak Debug pattern extends for free; `is_set` readers can use
  `!secret.is_empty()`.
- **LettreTransport stores the built transport plus the `from` address**; the
  credentialed builder is moved in at `new` and never re-readable. Manual Debug
  (sender only) instead of derive — the derive would ride lettre's own Debug
  impl into any log line.
- **Port 0 = unset → :587**: `starttls_relay` already sets SUBMISSION_PORT, so
  the code only overrides when the config names a port. This keeps
  `SmtpSection::default()` (port 0) boot-safe without changing the section.
- **Credentials skipped when both username and password are empty** — a no-auth
  relay on a trusted network still works; any non-empty field enables AUTH.
- **build_message is private** to the transport module: 04-05 builds
  OutboundEmail values, 04-06 calls send; neither needs the lettre Message type.

## Lessons

- The env-override test pattern in this repo is only safe when EVERY test that
  reads config through the env layer takes ENV_LOCK — a new env-setting test
  silently breaks parallel siblings that assert defaults. Take the lock in any
  test touching BOOKIE__* vars, even read-only ones.
- `{for:?}`-style format captures of Rust keywords compile-fail confusingly
  (`cannot find value r#for`); name capture identifiers anything but keywords.
- lettre's `Message::formatted()` is an inherent pub method even though the
  `EmailFormat` trait is private — tests can assert on raw RFC 5322 output
  without trait imports.
- When a written file shows `***` or `…` where code should be, suspect the
  editing pipeline's secret scrubbing, not the test run; verify with od/cargo
  before debugging syntax.

## Notes for next executor

The seam 04-04 through 04-07 build on, exact shapes:

- Module path bookie::email::transport exports four public items: SmtpTransport
  (trait, async_trait, one method send taking self-reference plus OutboundEmail
  by value, returning Result of unit type and TransportError; supertraits Send
  plus Sync), OutboundEmail (fields to, cc as Option of String, subject, html,
  text, and attachment as Option of a two-tuple holding a filename String and
  a byte vector; derives Debug, Clone, PartialEq, Eq), TransportError (unit
  variants Connect, Timeout, Server, Build; static sanitized Display), and
  LettreTransport with constructor new taking a reference to config::SmtpSection
  and returning Result of Self and TransportError.
- LettreTransport behavior: starttls_relay only (no plaintext mode); a config
  port of 0 keeps lettre's 587 submission default; an explicit port overrides;
  credentials are attached only when username or password is non-empty and are
  read from the SecretString fields exactly once at construction; Debug shows
  the from address only.
- Message assembly lives in the private build_message function inside
  src/email/transport.rs — text and html become a multipart alternative, cc is
  optional, and an attachment nests inside a mixed multipart with text/calendar
  content type for .ics filenames (octet-stream otherwise). Do not duplicate
  assembly elsewhere; extend that function.
- Config surface for later plans: RuntimeConfig has an email field of type
  EmailSection carrying template_dir as Option of PathBuf (04-05 override
  resolution) and four EmailKind values — confirmation, reminder, cancellation,
  reschedule — each with an enabled boolean defaulting true; 04-04 and 04-07
  must enforce those flags AT SEED TIME by never creating rows for disabled
  kinds (PD-39, no drain-side skipping). RuntimeConfig has a cron field of type
  CronSection whose secret is a SecretString; empty means unset and 04-06's
  cron endpoint must answer 503 in that case (D-25, TM-P4-10) with a
  constant-time compare when set. RuntimeConfig.host carries notify_email as
  Option of String (D-24): None means visitor-only notices, never an error.
- Env override names follow the shipped pattern: BOOKIE__CRON__SECRET,
  BOOKIE__HOST__NOTIFY_EMAIL, BOOKIE__EMAIL__TEMPLATE_DIR, and per-kind keys
  like BOOKIE__EMAIL__CONFIRMATION__ENABLED (double-underscore separator).
- Test seam: tests/common/mod.rs exports FakeTransport (fields: sends as a
  Mutex-guarded vector of OutboundEmail in send order, and inject_failure as an
  AtomicBool; methods new, recorded returning a cloned snapshot, count,
  set_failure) plus a fake_transport helper returning an Arc. Injected failure
  yields Err of TransportError::Connect. 04-06 drain tests and 04-07 e2e tests
  inject the fake through AppState; no test may touch a real SMTP server.
- The live-gate test tests/smtp_live.rs keys on BOOKIE_LIVE_SMTP equal to 1
  plus BOOKIE_LIVE_SMTP_HOST, BOOKIE_LIVE_SMTP_FROM, and creds via
  BOOKIE__SMTP__USERNAME / BOOKIE__SMTP__PASSWORD (optional BOOKIE__SMTP__PORT,
  default 587); it passes trivially when the gate is absent and must stay that
  way — no ignore attributes anywhere (0-ignored invariant).
- lettre is locked at 0.11.23 with features tokio1-rustls-tls, smtp-transport,
  builder and default-features disabled; native-tls and openssl must stay
  absent from the tree (check with cargo tree -i). webpki-roots exists at both
  0.26 (project pin) and 1.x (lettre's) — that duplication is expected, do not
  try to unify.
- Editing quirk: writing an inline struct-literal field named password with a
  constructor-plus-literal value gets scrubbed by the editing pipeline; bind
  the SecretString to a local variable first (both affected files in this wave
  already use that pattern).