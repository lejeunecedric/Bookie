---
one_liner: Four compile-time askama email kinds render through one PII-whitelisted field map with PD-33 text parts, build_ics attachment reuse, PD-38 fresh token links, and PD-35 override-dir resolution that never fails the send
requirements_completed:
  - MAIL-01
  - MAIL-04
---

# 04-05 SUMMARY — Email Rendering (askama Templates, Text Alternative, .ics Reuse, Override Dir)

## What was built

**`src/email/render.rs`** (new module, `pub mod render;` added to src/email/mod.rs — additive line only):

- **`RenderKind`** — enum with variants Confirmation, Reminder24h, Reminder1h, Cancellation, Reschedule. `as_str` returns the outbox kind strings ("confirmation", "reminder_24h", "reminder_1h", "cancellation", "reschedule") — identical vocabulary to what 04-04 seeds; `from_kind_str` maps a stored kind string back to the variant (Option). `is_actionable` marks the three link/attachment kinds; `template_file` returns the fixed override/embedded filename per kind (both reminder kinds share reminder.html).
- **`EmailContext`** — the per-send field map (PD-33 one-source-of-truth): booking id, attendee name + email, event title, host name, formatted slot line in the booking's own zone, base_url, host slug, event slug, optional fresh reschedule/cancel URLs (PD-38, actionable kinds only), optional countdown ("24 hours" / "1 hour"), optional old/new slot lines (reschedule), optional .ics bytes (actionable kinds only). **Whitelist rule (TM-P4-14): visitor notes and additional-attendee emails are never placed in the context** — no template or text builder can leak them.
- **`build_context`** — async builder taking pre-loaded rows (module rule: no SQL in the email layer; no HTTP-framework imports). For actionable kinds it issues a FRESH token pair through `tokens::issue_pair` (D-20 single emission path — the same call sites the booking pages use; expiry convention matches: the pair dies at meeting start) and builds the reschedule/cancel URLs from base_url + slugs + booking id. Latest-issuance-wins supersedes older links (PD-38 recorded consequence). Render logs carry booking id + kind only, never field-map contents.
- **`render_email`** — per-kind dispatch producing the 04-03 `OutboundEmail`: subject lines carry the kind markers ("Your booking: … on …", "Reminder: … starts in …", "Cancelled: …", "Rescheduled: …"); HTML from the embedded askama template, then PD-35 override resolution may shadow it; TEXT always present via `format!` builders over the same ctx (PD-33 — no second template set); attachment is the two-tuple ("booking.ics", bytes) for actionable kinds via `ics::build_ics` reuse (no second ICS generator; build_message in transport.rs already nests it as text/calendar), None for notices. The host Cc copy (PD-41) is 04-07's wiring — this seam leaves cc None.
- **PD-35 override resolution** — when `cfg.email.template_dir` is set, only the four fixed kind filenames are ever read (no user-controlled component reaches the path — no traversal). A present + readable file gets hand-rolled single-pass `{{token}}` substitution against the same field map (askama is compile-time — no runtime template engine; tokens substitute once, values are HTML-escaped for askama-autoescape parity, unknown tokens are left untouched so the operator sees their own typo). Missing dir / missing file / unreadable file → `tracing::warn!` (dir path + kind only, no contents) + embedded fallback. **Rendering NEVER fails the send because of an override problem.** Override HTML is operator-trusted content (TM-P4-15 trust boundary recorded in the plan).
- **`RenderError`** — two sanitized classes (Tokens, Template) with static Display strings; no field-map contents, no attendee email, no notes, no booking id in Display (TM-P4-14); underlying error chains are dropped, not forwarded.
- **Templates** — `templates/email/{confirmation,reminder,cancellation,reschedule}.html`: single-column table layout, inline CSS, system font stack, NO external assets/images/scripts (grep for http in templates/email/ is empty — TM-P4-14 no-tracking/no-IP-leak). Confirmation shows event/host/time + the two action links + .ics-attached note; reminder shows countdown framing + links; cancellation shows what was cancelled and when; reschedule shows old → new time (old degrades gracefully — see Notes).

## Test names added

`tests/email_render.rs` (8 tests, `mod common;` style, tests/common/mod.rs UNTOUCHED — wave-parallel discipline vs 04-04):

1. `all_four_kinds_render` — every kind: subject non-empty + kind marker; html AND text contain attendee name + event title (PD-33 dual parts always present).
2. `ics_attachment_on_confirmation_and_reminders` — actionable kinds carry attachment ending ".ics" with body starting BEGIN:VCALENDAR (build_ics reuse proof); cancellation + reschedule carry none.
3. `token_links_present_on_actionable_kinds` — actionable html contains base_url + both token URLs with non-empty 32-hex token params (built from a real `issue_pair` against the memory store); notices contain no "?t=" anywhere (PD-38 link-free).
4. `override_dir_shadows_embedded` — PD-35 branch 1: override file with tokens shadows embedded; marker + substituted attendee_name/event_title/when present in html; text part unaffected and free of the marker.
5. `override_dir_missing_file_falls_back` — PD-35 branch 2: dir exists, kind file absent → warn + embedded fallback, render succeeds.
6. `override_dir_unset` — PD-35 branch 3: template_dir None → embedded (default path).
7. `pii_exclusions` — TM-P4-14: fixture booking carries notes + an additional attendee; NEITHER string appears in html OR text for ANY kind (the .ics attachment keeps the shipped D-14 content rules and is deliberately outside the body whitelist).
8. `render_error_sanitized` — forced token-issuance failure (ghost booking id → FK violation) yields RenderError whose Display contains no attendee email, no notes, no booking id.

## RED/GREEN evidence

- **RED (wave start, TDD)**: tests written first against the not-yet-existing module → `cargo test --test email_render` failed with `error[E0432]: unresolved import bookie::email::render` (legitimate compile-error RED on a fresh module; full error list recorded in the pre-compaction window).
- **RED (gate pass 1)**: after the library landed, `cargo clippy --all-targets -- -D warnings` failed on the test file with two `doc list item without indentation` (clippy::doc_lazy_continuation) errors at tests/email_render.rs lines 9–10 — the module doc had a line starting with "+", which markdown parses as a list bullet. Fixed by rewording (no assertion changes).
- **GREEN**: `cargo test --test email_render` → 8 passed / 0 failed / 0 ignored. `cargo fmt --check` exit 0. `cargo clippy --all-targets -- -D warnings` exit 0. Full aggregated suite: **262 passed / 0 failed / 0 ignored** (baseline 254 at 34a01cb + 8 new; 0-ignored invariant intact). `cargo tree -i native-tls` still errors (absent) — dependency graph untouched.

## Deviations

- **Commit split differs from the plan's task order**: the plan gates Task 1 on "compile + the Task-2 suite", but a core-only intermediate state cannot compile the Task-2 suite (it calls the three-arg render_email and exercises PD-35) and cannot pass `clippy -D warnings` (the cfg parameter and template_file would be dead code). The two tasks therefore landed as: commit `3ef5ea7` (feat — four templates + mod.rs + the FULL render.rs including PD-35 resolution) and commit `47f8779` (test — the acceptance suite). Both commits are individually clippy-clean; the suite passes at HEAD.
- **Doc-comment wording vs acceptance greps**: the plan's Task-1 acceptance says `grep -rn "axum" src/email/` must stay empty; the module doc originally named axum explicitly ("never imports axum"). Reworded to "never imports the HTTP framework" so the literal grep is empty. Cosmetic only.
- **Test-file doc reflow**: the "+"-leading doc line described above had to be reworded to satisfy clippy's doc lint. No test semantics changed.
- No pre-existing test failed at any point; no migrations added; tests/common/mod.rs unmodified; .planning/ untouched except this SUMMARY.

## Decisions

- **PD-35 token substitution is single-pass and escaping**: substituted values are never rescanned (a value containing token syntax cannot chain), and values are HTML-escaped for parity with askama autoescape on the embedded path. The token set is documented in render.rs (14 tokens mirroring the EmailContext fields); Option fields that are None substitute to empty, unknown tokens pass through untouched.
- **Reschedule `old_when` stays None at render time**: the 04-02 move flow updates the booking row in place, so the old slot is not recoverable from the row alone. The template and text builder degrade gracefully (new time only). If a later plan wants the old slot in the notice, the context builder needs an extra input — recorded here so 04-07 does not discover it late.
- **Token links are built at render time, not seed time**: each send issues a fresh pair through the shipped single emission path, so the newest email/page always holds the live links and older links land on the shipped Used-state page (PD-38 consequence, PD-29 copy stays honest).
- **Subject lines are NOT overridable** (PD-35 body-only override, recorded in the plan) — only the HTML body can be shadowed by template_dir.
- **The .ics attachment is deliberately outside the PII body whitelist**: it reuses the shipped build_ics content rules (D-14), which include notes; the plan scopes PII minimization to bodies (html + text), and the pii_exclusions test documents this boundary.

## Lessons

- The plan's Task-1 gate ("compile + the Task-2 suite") silently couples the two tasks when the suite is written first (TDD): a core-only commit is not clippy-clean because the mandated signature's cfg parameter has no consumer until the override resolution exists. When a plan's tasks share a file and a gate, commit the coupled code together and split only what stays independently green.
- Rustdoc treats a leading "+" (or "-" / digit-dot) in a `//!` line as a markdown list marker; clippy's doc_lazy_continuation then demands indentation on following lines. Avoid starting doc lines with bare list-like punctuation.
- Acceptance criteria that are literal greps (e.g. "grep -rn axum src/email/ empty") can be tripped by the word appearing in a comment that documents the rule itself — phrase module-rule docs without the forbidden token.

## Notes for next executor

### For 04-06 (durable-outbox drain)

The render seam is ready. Per claimed outbox row: load the booking with models::booking_by_id (pool or transaction executor), then load the event type — note models.rs currently exposes event_type_by_slug but has NO by-id lookup, so you will need a small event_type_by_id helper in the data layer (a plain select by primary key on the event types table) or an equivalent query on the executor you hold. Map the row's kind string to the render kind with RenderKind::from_kind_str; the stored strings ("confirmation", "reminder_24h", "reminder_1h", and 04-07's "cancellation", "reschedule") already match RenderKind::as_str exactly. Then call the async context builder — it takes a pool reference, booking row reference, event type row reference, runtime config reference, and render kind, and returns the email context or a sanitized render error; issue its token pairs happen inside via the single emission path. Then call the synchronous render function — it takes the render kind, a context reference, and a config reference, and returns the outbound email or a render error. Feed the outbound email to the SmtpTransport send method (trait from 04-03; the FakeTransport double in tests/common is the test seam). Both error types are already sanitized: RenderError Display strings are static and safe to store in the outbox last_error column, as is TransportError; store the error class only (PD-42 / TM-P4-14). The per-kind enabled booleans live in the email section of RuntimeConfig and match the kind strings; 04-04 gates at seed time via OutboxSeedPolicy, so decide whether the drain re-checks flags (config can change between seed and drain) — a re-check keyed off RenderKind::as_str against the config section is the natural shape. Reminder fire times were computed at seed time by 04-04; the drain only sends what is due.

### For 04-07 (cancellation + reschedule notices)

Seed notices with the existing outbox seed_notice function (executor-generic, takes booking id, kind string, and now) — use the kind strings "cancellation" and "reschedule"; both already map through RenderKind::from_kind_str and both templates are built, tested, and inert until seeded. Notices render link-free and attachment-free by design (PD-38) — do not add token URLs or .ics to them. The host Cc copy (PD-41) is wired outside the renderer: render_email leaves cc None; set it from the host notify_email config field when draining notice kinds, remembering the recorded PII acceptance that the Cc copy necessarily carries the visitor's name and email (recipient-needed, not minimized). For the reschedule notice the old slot line is currently unavailable — the booking row holds only post-move times (04-02 moves in place) — so the notice shows the new time only; if the product wants old-then-new, thread the old slot into the context as an extra input at seed or drain time rather than trying to recover it from the row. The email config section's four enabled flags (confirmation, reminder, cancellation, reschedule) already exist from 04-03 for gating.

### Environment reminders (verified this wave)

Askama compiles templates/email at build time; a brand-new template file sometimes needs a src file touched or cargo clean to re-embed (hit this class of pitfall before — if a template edit does not show up, touch src/email/render.rs or cargo clean -p bookie). The inline lint tool emits false E0670 edition errors on edition-2024 async fns — cargo is the source of truth. Config-reading tests must take the ENV_LOCK mutex; the override tests here avoid env entirely by mutating the test config struct directly.