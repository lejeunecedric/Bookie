---
phase: 02-real-availability-caldav-busy-read-rules-engine
plan: 06
one_liner: "Provider reality + documentation: README states the CAL-07 Google-bridge requirement up front (before Quickstart), docs/PROVIDERS.md is the first-class interop matrix (Infomaniak kSuite included, Google bridge-only — never native), docs/MANUAL-TEST-CHECKLIST.md is the Phase 2 exit criterion (Radicale steps verified LIVE against 3.9.3, cloud providers + Google docs-check), tests/docs_contract.rs locks all of it (12 contract tests); live verification also surfaced and fixed two real Radicale interop bugs (dual-namespace calendar-home-set PROPFIND; FREEBUSY property-parameter parsing) — 192 tests (baseline 178 + 14)"
requirements_completed: [CAL-07]
subsystem: docs + config-example + docs-contract-tests (+ 2 live-verified CalDAV interop fixes)
tags: [rust, docs, caldav, radicale-interop, ssrf-escape-hatch, fail-closed, tdd, docs-contract]

requires:
  - phase: 02 (plan 02-02)
    provides: "bookie caldav-test CLI with the 6-step discovery chain + PD-7 Google-401 bridge hint (documented in README per this plan); request-time SSRF guard with allow_private loopback escape hatch (used by the Radicale checklist section)"
  - phase: 02 (plan 02-03)
    provides: "TTL busy_cache (300 s code constant — PD-22 keeps it out of config), CaldavProvider sticky free_busy_supported, D-13 fail-closed render (the checklist's unreachable state verifies exactly this seam)"
  - phase: 02 (plan 02-05)
    provides: "the three BOOK-06 no-slot states with exact rendered copy (checklist §7 asserts each state is observable and distinct); reason_copy closed mapping (checklist quotes fixed copy only)"

provides:
  - "README.md — NEW section 'Google Calendar: bridge-only in v1' positioned BEFORE Quick start (CAL-07): vdirsyncer 0.21.x / DavX5 → any password-auth CalDAV server (Radicale, Baïkal, Nextcloud); zero Google-specific code, no stored Google tokens, no XOAUTH2 in v1; the opaque-401-loop failure mode without the bridge; bookie caldav-test documented in the CLI block incl. the Google-401 hint. Links to both Phase-2 docs."
  - "docs/PROVIDERS.md — NEW provider interop matrix (research §2, facts re-verified against provider docs 2026-12-16): Nextcloud (/remote.php/dav/, app password, Authorization-on-every-request, PHP-proxy quirk), Radicale (3.9.3, dev-only pip install, never a runtime dep, unreliable time-range filter → client-side re-filter), Fastmail (caldav.fastmail.com, trailing slash significant, app-specific password), iCloud (caldav.icloud.com, app-specific password, cross-host pNN hrefs, ~1 req/s floor, 403-vs-504 ambiguity since 2026-08), Infomaniak kSuite FIRST-CLASS (sync.infomaniak.com, UPPERCASE Infomaniak ID + application password generated at config.infomaniak.com, zero provider-specific code), Google (bridge-only — never native; basic auth retired; legacy /calendar/dav deprecated), Zoho/Zimbra secondary (empty calendar-data / multiget gaps). Secrets posture + the 300 s busy-cache TTL code constant (PD-22 deferral documented here, NOT in config)."
  - "docs/MANUAL-TEST-CHECKLIST.md — NEW Phase 2 exit criterion: §0 prerequisites; §1 Radicale LIVE-VERIFIED 2026-12-16 (pip install radicale, caldav-test all-6-steps-ok with real observed output, busy exclusion incl. RRULE weekly occurrence, unreachable fail-closed with zero slots + role=status banner + 60 s self-heal, provider restart self-heal); §2–§5 Nextcloud/Fastmail/iCloud/Infomaniak per-provider sections with real endpoints + credential shapes (placeholder credentials only); §6 Google = documentation check only, no live test (CAL-07); §7 the three BOOK-06 states with exact rendered copy + trigger recipes; sign-off block."
  - "config.example.toml — [[caldav]] comments now point at docs/PROVIDERS.md and carry the per-provider credential shapes (Infomaniak UPPERCASE ID called out); stale 'inert until Phase 2' notes on rule fields + per-event hours corrected to Phase-2-enforced. NO new keys: busy_cache_ttl_secs stays unimplemented/undocumented per PD-22 (deferred to Phase 6 dashboard CRUD); the contract test asserts its absence."
  - "tests/docs_contract.rs — NEW test binary (auto-discovered; no Cargo.toml churn): 12 contract tests encoding the plan's acceptance criteria as machine-checkable assertions (bridge-section-before-quickstart ordering, CAL-07 facts, caldav-test/401-hint docs, doc links, Infomaniak first-class ≥3 mentions + both endpoints, all 7 matrix providers, bridge-only wording, 300 s TTL constant, PD-22 key absence, checklist caldav-test ≥3 mentions, per-provider sections, Radicale dev-only + Cargo.toml cleanliness, Google docs-check-only, three BOOK-06 states + zero slots). Doc drift now fails the suite."
  - "src/calendar/discovery.rs + src/calendar/caldav.rs — two live-verified Radicale interop fixes (OUT OF PLAN, see Deviations): PROPFIND_BODY requests calendar-home-set in BOTH DAV: and caldav: namespaces (RFC 4791 §5.3.1); parse_vfreebusy matches the property NAME segment before any ';' parameter (RFC 5545 §3.1) with Untrusted-degradation on garbled values (TM-P2-15 fail-closed preserved). +2 regression unit tests."
---

# 02-06 SUMMARY — Provider reality + documentation (wave 5, LAST plan of Phase 2)

## What was built

**Task 1 — README up-front bridge statement + docs/PROVIDERS.md matrix + config comments + contract tests (CAL-07, D-10, PD-21, PD-22).**

- `README.md`: new section **"Google Calendar: bridge-only in v1"** placed
  *before* Quick start — vdirsyncer (0.21.x) or DavX5 sync Google into a
  password-auth CalDAV server (Radicale, Baïkal, Nextcloud); Bookie ships
  zero Google-specific code, stores no Google tokens, no XOAUTH2 in v1.
  Documents the opaque-401-loop failure mode without the bridge and the
  `bookie caldav-test` PD-7 hint as the documented escape. CLI block and
  provider list updated; links to both Phase-2 docs.
- `docs/PROVIDERS.md`: the interop matrix per research §2 — every claim
  re-verified against provider documentation on 2026-12-16 (Infomaniak FAQ
  1701: uppercase ID + application password from config.infomaniak.com;
  Google: basic auth retired, OAuth2-over-HTTPS only, legacy
  `/calendar/dav` deprecated). Google is bridge-only; native support is a
  deferred V2 decision (V2-05). Zoho/Zimbra as secondary rows. The
  busy-cache TTL is documented here as the **300 s code constant** —
  PD-22 keeps `busy_cache_ttl_secs` out of config until Phase 6.
- `config.example.toml`: comment-only changes — provider pointers,
  Infomaniak credential shape, corrected Phase-2-enforced notes. No keys
  added, no values changed (Phase-1 config-parse tests unaffected).
- `tests/docs_contract.rs`: 7 task-1 contract tests. **TDD:** RED captured
  first (7 failed — `docs/PROVIDERS.md` absent, bridge headings missing,
  README pointers absent), then GREEN 7/7 after authoring the docs.

**Task 2 — docs/MANUAL-TEST-CHECKLIST.md, the Phase 2 exit criterion.**

- Per-provider sections (Radicale, Nextcloud, Fastmail, iCloud,
  Infomaniak, Google-docs-check) with real endpoints, real credential
  shapes, placeholder secrets only, and the iCloud-specific traps
  (cross-host `pNN` hrefs, 403-vs-504 ambiguity, ~1 req/s).
- The Radicale section was **executed live** against Radicale 3.9.3
  (pip-installed in a scratch venv, localhost, throwaway creds):
  `bookie caldav-test` → all 6 steps ok, exit 0; boot seeding → 1 VEVENT
  calendar; slot page correctly excluded Dec 17 10:00–10:45 (single event)
  and Dec 18 14:00–14:45 (RRULE:FREQ=WEEKLY occurrence); killing Radicale +
  cache staleness → "Calendar temporarily unavailable — no slots can be
  shown right now." banner with `role="status"`, 60 s self-heal poll, and
  **zero slots** (D-13 fail-closed); restarting Radicale → slots returned.
  The checklist quotes the real observed CLI output.
- §7 pins the three BOOK-06 no-slot states (02-UI-SPEC) with exact rendered
  copy and trigger recipes, including "reachable-but-busy never shows the
  unreachable banner".
- 5 task-2 contract tests appended. **TDD:** RED captured (5 failed —
  panic at `repo_file`: `docs/MANUAL-TEST-CHECKLIST.md must exist for the
  02-06 docs contract`), then GREEN 12/12.

**Out-of-plan (required by the plan's own acceptance criteria — see Deviations): two Radicale interop fixes**, found *because* the checklist was run live instead of transcribed from research:

1. `src/calendar/discovery.rs` — `PROPFIND_BODY` requested
   `<d:calendar-home-set/>` in the DAV: namespace. RFC 4791 §5.3.1 defines
   it as a **caldav:** property; strict servers (Radicale verified) answer
   the DAV: form with an empty 404 propstat → `caldav-test` step 3 failed
   ("response contained no discoverable href") and boot seeding produced
   zero calendars → the whole CalDAV path was silently dead against
   Radicale. Fix: request it in **both** namespaces (parser matches by local
   name, so lenient servers keep working).
2. `src/calendar/caldav.rs` — `parse_vfreebusy` compared the whole
   pre-colon key against `FREEBUSY`. Radicale sends
   `FREEBUSY;FBTYPE=BUSY:<start>/<end>` (RFC 5545 §3.1 property
   parameters), so **every period was dropped → Trusted(empty) →
   phantom-free slots** (a TM-P2-15 violation observed live: 10:00–10:45
   bookable during a real 10:00–11:00 event). Fix: match the property NAME
   segment only; a colon inside a parameter value now degrades to
   `Untrusted` → `calendar-query` fallback, never to a trusted empty busy
   set. Two regression unit tests added.

## Test names

`tests/docs_contract.rs` (new binary, 12 tests):
`readme_google_bridge_section_comes_before_quickstart`,
`readme_bridge_section_states_the_cal07_facts`,
`readme_documents_caldav_test_and_the_google_401_hint`,
`readme_links_the_phase2_docs`,
`providers_doc_is_the_first_class_interop_matrix`,
`providers_doc_documents_the_busy_cache_ttl_constant`,
`config_example_points_at_providers_and_omits_unimplemented_keys`,
`checklist_exists_and_drives_caldav_test`,
`checklist_has_a_section_per_provider`,
`checklist_marks_radicale_dev_only`,
`checklist_google_section_is_docs_check_only`,
`checklist_covers_the_three_book06_states`.

New unit tests (src/calendar/caldav.rs):
`parses_radicale_style_freebusy_with_parameters`,
`freebusy_line_with_colon_in_parameter_degrades_to_untrusted`.

**Delta: 178 → 192 passed / 0 failed / 0 ignored** (+12 docs_contract, +2
caldav unit tests). Gate at plan end: `cargo fmt --check` exit 0,
`cargo clippy --all-targets -- -D warnings` exit 0, full `cargo test` exit 0.

## Deviations

- **OUT-OF-PLAN SOURCE EDITS (2 files, commit `7ab13bf`):**
  `src/calendar/discovery.rs` and `src/calendar/caldav.rs`. The plan's
  green-state note says "docs + example-config comments only; no source or
  test code changes" — but the plan's own Task-2 acceptance requires an
  *executable* checklist whose Radicale steps pass ("run `bookie
  caldav-test` (all steps OK)", busy exclusion observable). Live execution
  proved both impossible without these fixes (step-3 namespace failure;
  phantom-free slots from dropped FREEBUSY periods). Both fixes are
  minimal, RFC-grounded, covered by regression tests, and verified live
  end-to-end (caldav-test 6/6 ok; correct slot exclusion; fail-closed
  unreachable + self-heal). Full suite green with them.
- **`busy_cache_ttl_secs` config key NOT added:** the orchestrator prompt's
  generalization said the PD-22 deferral "lands here" in
  config.example.toml, but the plan's PD-22 text explicitly defers the key
  to Phase 6 ("the example file never documents an unimplemented key") and
  says "This plan documents the constant in PROVIDERS.md instead". The
  prompt also states the plan's frontmatter governs over its
  generalization — followed the plan. The contract test
  `config_example_points_at_providers_and_omits_unimplemented_keys`
  actively asserts the key's absence.
- **Test count 192, not 190:** the +2 above the expected 178+12 are the
  regression unit tests that accompany the out-of-plan fixes.
- No pre-existing test failures encountered; no flakes observed.

## Decisions

- **Dual-namespace `calendar-home-set` request** (rather than switching to
  caldav:-only): keeps already-working lenient servers working while fixing
  strict ones; the response parser matches by local name, so no parser
  change was needed. Verified live against Radicale; the wiremock fixtures
  (DAV:-namespaced responses) still pass unchanged.
- **FREEBUSY parameter handling degrades to `Untrusted`, never to
  `Trusted(empty)`:** a garbled period (e.g. colon inside a parameter
  value) forces the `calendar-query` fallback — fail-closed per TM-P2-15.
  Explicitly regression-tested in both directions.
- **Google retirement wording:** docs state the timeline facts
  (Workspace basic auth retired from 2024-09-30; consumer accounts
  completed by 2025-05-01; legacy endpoint deprecated) rather than betting
  on a single contested date; the load-bearing claim (OAuth2-only, bridge
  required) is unambiguous.
- **Checklist quotes real observed output**, including the well-known-404
  escape-hatch line and the exact banner copy — a human can diff their run
  against it.
- **PD-22 respected over prompt generalization** (see Deviations) — the
  example config never documents an unimplemented key.
- Test-process hygiene: scratch Radicale/bookie processes were stopped
  before completion; all scratch artifacts (venv, throwaway creds, test DBs)
  live outside the repo under the Hermes scratch dir and are never committed.

## Lessons

- **Fixtures that echo the client's own assumptions cannot catch
  namespace/protocol bugs.** `tests/caldav_discovery.rs` echoed
  `<d:calendar-home-set>` (the same wrong namespace as the request), and no
  wiremock mount asserted the request body — 178 green tests coexisted with
  a CalDAV path that was dead against a strict server. Fixtures for future
  protocol work should be recorded from real servers, and at least one test
  should assert the request side.
- **Run the manual checklist; don't transcribe it.** Two real bugs
  (discovery namespace, FREEBUSY parameters) were invisible to the entire
  automated suite and obvious within minutes of pointing the shipped binary
  at a real Radicale. The "Phase 2 exit criterion" earned its name.
- **RFC 5545 property parameters are real-world common** (`FREEBUSY;FBTYPE=`
  …). Any hand-rolled iCalendar line parser must split the NAME segment
  before comparing property names.
- `pkill -f` / `pgrep -f` patterns match the invoking shell's own command
  line and killed this session's terminal twice — kill background test
  processes by exact PID from `ps -eo pid,comm` instead.
- The inline-lint E0670 "async fn in Rust 2015" errors recurred on every
  edit to `src/calendar/*.rs` — confirmed false positives again (cargo is
  truth; fmt/clippy/test all green).

## Notes for phase verification

- Phase 2 closes here. Suggested verification anchors: (1) `cargo test` =
  192/0/0 with the gate trio green; (2) README bridge section precedes
  Quick start and matches the shipped PD-7 hint; (3) `docs/PROVIDERS.md`
  states Google bridge-only with no native-API claim anywhere; (4)
  `tests/docs_contract.rs` passes (it fails loudly on any doc drift,
  including re-introducing `busy_cache_ttl_secs` into config); (5) if a
  Radicale instance is available, checklist §1 reproduces end-to-end — the
  two interop fixes are in `7ab13bf` and regression-tested.
- The wiremock discovery fixtures still emit DAV:-namespaced
  `calendar-home-set` responses; they pass (parser matches by local name)
  but a future plan may want a caldav:-namespaced fixture variant to lock
  in the RFC-compliant shape on both request and response sides.