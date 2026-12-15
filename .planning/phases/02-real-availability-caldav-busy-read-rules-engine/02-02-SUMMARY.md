---
phase: 02-real-availability-caldav-busy-read-rules-engine
plan: 02
one_liner: "CAL-01 + SEC-02 (request-time half) closed: Cargo pins reqwest 0.13 (features rustls/http2 — NOT the dead rustls-tls name) + quick-xml 0.42 + webpki-roots 0.26 + wiremock 0.6 dev + icalendar recurrence; request-time resolve-then-pin SSRF client factory (pinned_client/pin_for, closes the DNS-rebinding TOCTOU, PD-6); six-step CalDAV discovery chain (well-known RFC 6764 → principal → calendar-home-set → VEVENT-filtered calendar list → report-set probe) with per-step StepResult failure semantics; bookie caldav-test CLI (D-10) with the Google OAuth2 bridge hint on 401 (PD-7); 113 tests (baseline 100 + 13)"
requirements_completed: [CAL-01, SEC-02]
subsystem: calendar-discovery
tags: [rust, caldav, ssrf, discovery, cli, wiremock, quick-xml, reqwest, tdd]

requires:
  - phase: 02 (plan 02-01)
    provides: "bookie::calendar::ssrf::{resolve_and_check, url_host, SsrfBlock::{Blocked,Unresolvable}}, CaldavSection.allow_private/exclude_calendars, SecretString (new(String)/expose), FileConfig/resolve/load_config_or_default, models::excluded_by_list, Store::connect 0600 perms"

provides:
  - "bookie::calendar::ssrf — pinned_client(base: &reqwest::Url, allow_private: bool) -> Result<reqwest::Client, SsrfBlock>; pinned_client_with_timeouts(base, allow_private, connect: Duration, read: Duration) -> Result<reqwest::Client, SsrfBlock>; pin_for(host: &str, allow_private: bool) -> Result<IpAddr, SsrfBlock>; consts DEFAULT_CONNECT_TIMEOUT (10s) / DEFAULT_READ_TIMEOUT (30s). Resolve-then-pin: resolves the host, rejects when ANY resolved IP hits the 02-01 blocklist unless allow_private, then builds a Client whose DNS is pinned to the vetted IPs; redirects NOT followed by the client (Policy::none) — discovery enforces same-host-only redirect policy itself."
  - "bookie::calendar::discovery — StepStatus::{Ok, Unresolvable, Connect, Timeout, Blocked, AuthFailed, Forbidden, NotFound, ProxyTrap, ServerQuirk}; StepResult { step: usize, name: String, url: String, status: StepStatus, resolved_url: Option<String>, detail: String }; async discover(base: &str, username: &str, password: &SecretString, allow_private: bool) -> Vec<StepResult>; async discover_with_timeouts(base, username, password, allow_private, connect: Duration, read: Duration) -> Vec<StepResult>. Steps: 0 normalize+SSRF-pin, 1 well-known (RFC 6764), 2 principal, 3 calendar-home-set (cross-host href re-pinned), 4 calendar list (VEVENT-filtered), 5 report-set probe. Read-only (GET/PROPFIND); NOT wired into the server (02-04 owns the provider)."
  - "bookie caldav-test [--config <path>] CLI subcommand — walks discover() per [[caldav]] entry, prints 'step N/name: status — detail' per step, exits non-zero if any step of any entry fails, appends the PD-7 Google OAuth2 bridge hint on a 401 whose host contains 'google'. Password never appears in output (test-asserted)."
  - "Cargo.toml — reqwest 0.13 (default-features=false, features rustls+http2), quick-xml 0.42, webpki-roots 0.26, dev-dep wiremock 0.6, icalendar features [chrono-tz, recurrence]. Cargo.lock committed with it."
---

# 02-02 SUMMARY — Connection truth: dependency groundwork, request-time SSRF pinning, discovery chain, `bookie caldav-test` (wave 2)

## What was built

**Task 1 — dependency groundwork + request-time SSRF pinning (SEC-02, TM-P2-05).**
`Cargo.toml` gains the Phase-2 HTTP/XML/test stack: `reqwest = { version =
"0.13", default-features = false, features = ["rustls", "http2"] }` — the TLS
feature is named `rustls` since 0.13.0, **not** the dead `rustls-tls` name
(research C1; copying STACK.md verbatim breaks the build), `quick-xml = "0.42"`
(String-Ergonomics release: Cow events, no `decoder()`, `Reader::from_str`
validates UTF-8), `webpki-roots = "0.26"`, dev-dependency `wiremock = "0.6"`,
and the `icalendar` line gains the `recurrence` feature (C6 — pulls rrule whose
`Tz` wraps `chrono_tz::Tz`, same tz stack, no `time` crate). aws-lc-rs stays
the default crypto provider (PD-5); the musl/Phase-7 risk is recorded as a
Cargo.toml comment next to the reqwest line. `src/calendar/ssrf.rs` adds the
resolve-then-pin client factory: `pinned_client(&Url, allow_private)` and
`pinned_client_with_timeouts(&Url, allow_private, connect, read)` resolve the
host through the existing `resolve_and_check`, reject when **any** resolved IP
matches the 02-01 blocklist unless `allow_private` opts out, then build a
`reqwest::Client` whose DNS is **pinned** to the vetted IPs so the connect
target is exactly the checked target (closes the DNS-rebinding TOCTOU, PD-6).
`pin_for(host, allow_private) -> Result<IpAddr, SsrfBlock>` returns the single
vetted IP for simple flows. The client uses `Policy::none()` — redirects are
not followed by the transport; `discovery` enforces same-host-only redirect
policy itself so credentials never reach a cross-host `Location`. Timeout
constants: 10s connect / 30s read.

**Task 2 — discovery chain + `bookie caldav-test` (CAL-01, D-10, TM-P2-06/07).**
New `src/calendar/discovery.rs` walks the real CalDAV discovery chain and
reports each step individually. `StepResult { step, name, url, status,
resolved_url, detail }` with `StepStatus ∈ {Ok, Unresolvable, Connect, Timeout,
Blocked, AuthFailed, Forbidden, NotFound, ProxyTrap, ServerQuirk}` — transport
failures are deliberately distinct from HTTP-status failures (a timeout is not
a 4xx/5xx). The chain: **step 0** normalize the base URL (trailing slash
deliberate) + SSRF resolve-then-pin; **step 1** `GET /.well-known/caldav`
(RFC 6764) — 301/302 same-host → real endpoint, 404 → the user URL *is* the
endpoint (escape hatch noted in detail), 401 → `AuthFailed` ("auth required at
discovery"), cross-host `Location` → `ProxyTrap` ("broken proxy config", never
followed); **step 2** PROPFIND Depth 0 on the DAV root for
`current-user-principal` (401 → `AuthFailed`, 403 → `Forbidden`, 404 →
`NotFound`, 411/405/5xx → `ServerQuirk`); **step 3** PROPFIND Depth 0 on the
principal for `calendar-home-set`, resolving the returned href **against the URL
that answered** and re-pinning that host through the SSRF guard (iCloud
`pNN-caldav.icloud.com` cross-host pattern); **step 4** PROPFIND Depth 1 on the
home listing collections, keeping only `resourcetype` contains `calendar` AND
`supported-calendar-component-set` contains `VEVENT` (birthday/contact skipped);
**step 5** optional `supported-report-set` probe on the first VEVENT calendar.
XML is parsed with quick-xml 0.42 `Reader::from_str` + `read_event` (no
`decoder()`); element/attribute matching is by `QName::local_name()` so
namespaced and un-namespaced vendor XML both work. Cross-cutting: `Authorization:
Basic *** is sent proactively on **every** request via the single sanctioned
`SecretString::expose()` call site in `send()` (never 401-challenge-retry);
per-step connect/read timeouts are distinct from HTTP-status failures; `detail`
strings never contain credentials. `src/main.rs` adds the `CaldavTest { config }`
subcommand: loads config, runs `discover()` per `[[caldav]]` entry, prints one
line per step (`step N/name: status — detail`), exits non-zero if any step of
any entry fails, and appends the PD-7 one-line Google OAuth2 bridge hint on a
401 whose host contains "google". The discovery module is **not** called by the
server yet (CaldavProvider lands in 02-04); `serve` behavior and every Phase 1
test are untouched.

## Tests (TDD: RED captured before implementation, per task)

**RED evidence, Task 1** (`cargo test --lib ssrf` against the not-yet-written
factory — legitimate compile-failure RED): `error[E0425]: cannot find function
'pinned_client'` ×2. All new deps (reqwest, aws-lc-sys, quick-xml,
webpki-roots, rrule) compiled cleanly in the same run, re-validating PD-5 on
this host.

**GREEN evidence, Task 1:** `cargo test --lib ssrf` 3/3 passed, including the
named acceptance test `pinned_client_rejects_blocked_host` (asserts
`pinned_client(&Url::parse("https://127.0.0.1/"), false)` is
`Err(SsrfBlock::Blocked{..})` and `pinned_client(.., true)` is `Ok`).
Acceptance greps: `grep -n "rustls-tls" Cargo.toml` → nothing (the PD-5 comment
was reworded so the dead feature name appears nowhere in the manifest);
`cargo tree -i reqwest` → rustls + aws-lc-rs, **no** `openssl-sys`/`native-tls`
(`openssl-probe` only enters via `rustls-native-certs`, a harmless config
probe); `grep -n "recurrence" Cargo.toml` → the icalendar features line;
`grep -n "wiremock" Cargo.toml` → the dev-dependency. Full suite at this
commit: **101 passed** (baseline 100 + 1).

**RED evidence, Task 2** (`cargo test --test caldav_discovery` against the
not-yet-written module — legitimate compile-failure RED): `error[E0432]:
unresolved import 'bookie::calendar::discovery'` + `error[E0433]: cannot find
'discovery' in 'calendar'` ×2 → "could not compile `bookie` (test
\"caldav_discovery\") due to 4 previous errors". One *real* bug also surfaced
in the RED run and was fixed before implementing: `error[E0308]` —
`SecretString::new(PASS)` passed `&str` where `secrets.rs:15` requires `String`
(fixed to `PASS.to_string()`). The inline lint's 12× `E0670 'async fn' not
permitted in Rust 2015` echoes are the known false positive (lint parses without
`--edition 2024`) and were ignored; cargo is the source of truth.

**GREEN evidence, Task 2:** `cargo test --test caldav_discovery` 12/12 passed —
`happy_chain_all_steps_ok`, `non_vevent_collection_filtered_out`,
`cross_host_home_href_resolved_against_answering_url`,
`auth_401_at_principal_maps_to_auth_failed`,
`server_quirk_405_at_principal_maps_to_server_quirk`,
`forbidden_at_home_maps_to_forbidden`,
`well_known_404_uses_endpoint_escape_hatch`,
`cross_host_redirect_is_proxy_trap_not_followed`,
`timeout_step_distinct_from_http_status`,
`blocked_loopback_url_without_allow_private`, `google_401_prints_bridge_hint`,
`cli_happy_chain_exits_zero_prints_steps`. All ten plan-named acceptance tests
are present, plus the CLI exit-code test and the 405 server-quirk fixture.
Acceptance greps: `grep -rn "expose()" src/calendar/discovery.rs` → **exactly
one** call site (line 530, Basic-auth header construction in `send`);
`grep -n "userinfo\|password" tests/caldav_discovery.rs` → the leak-assert
tests exist (`!combined.contains(PASS)` in both the happy-chain and the
Google-hint CLI tests). Fixtures are hand-written DAV XML served by in-process
wiremock scoped mocks — **no real servers, no real credentials** (fixture
credential `alice` / `fixture-not-a-real-secret`).

**Baseline delta:** 100 passed (2026-12-15 HEAD `c399223`) → **113 passed / 0
failed / 0 ignored** (full `cargo test`, 2026-12-15): lib 46→47 (Task 1 pinning
test), integration 54→66 (caldav_discovery 0→12). Gate: `cargo fmt --check`
clean, `cargo clippy --all-targets -- -D warnings` clean, full suite green.

## Deviations

- **`webpki-roots` is pinned but not yet wired into the trust store.** The plan
  adds `webpki-roots = "0.26"` for zero-system-certs TLS roots, but reqwest
  0.13's `rustls` feature hardcodes `rustls-platform-verifier` (the OS trust
  store), and webpki-roots 0.26's legacy `webpki::TrustAnchor` does not convert
  cleanly into `reqwest::Certificate`. So the dependency is declared as
  groundwork (Task 1 acceptance — "add webpki-roots" — is met and the build is
  green), while the actual embedded-root trust-store wiring is deferred to
  Phase 7 (DEPLOY-01, the static-binary proof). Recorded in the Cargo.toml
  comment next to the pin. No acceptance criterion required the wiring.
- **`StepStatus` is a superset of the plan's enumerated set.** The plan's action
  prose listed `{Ok, AuthFailed, NotFound, Forbidden, Timeout, ProxyTrap,
  Blocked, Parse}`; the implementation uses `{Ok, Unresolvable, Connect,
  Timeout, Blocked, AuthFailed, Forbidden, NotFound, ProxyTrap, ServerQuirk}`.
  Rationale: research §1.1 requires transport timeouts to be *distinct* from
  HTTP-status failures, so transport is split into `Unresolvable` / `Connect` /
  `Timeout`; and the action's own "411/405 → server-quirk status" names
  `ServerQuirk` (XML-parse/body-read failures also map to it in place of a
  separate `Parse` variant). Every named acceptance test and every failure
  semantic in the plan is representable. `StepResult` field types are
  `step: usize` / `name: String` (plan prose said `u8` / `&'static str`); the
  named tests read these fields and pass.
- **D-12 exclusion matching is NOT wired into 02-02 discovery.** The prior
  executor's note suggested wiring `models::excluded_by_list` into discovery to
  set `calendars.check_busy = 0`, but 02-02 discovery is read-only (no DB
  access — it returns `Vec<StepResult>`), so there is nowhere to persist
  `check_busy`. The VEVENT filter in step 4 is implemented; the
  exclusion → `check_busy = 0` wiring belongs to 02-04 (CaldavProvider) at
  calendar-persistence time. `discover()` therefore does not take an exclusion
  list. See notes_for_next_executor.
- **One test beyond the plan's named list:** `server_quirk_405_at_principal_maps_to_server_quirk`
  (added in a follow-up commit) covers the Task 2 *action*'s "411/405 →
  server-quirk status" fixture, which was not in the named acceptance-test list
  but is an explicit action requirement; it exercises the previously-untested
  `map_status → ServerQuirk` path. No out-of-plan files touched.

## Decisions

- **Resolve-then-pin, not check-then-connect (PD-6).** `pinned_client*`
  resolves the host, checks **every** returned IP against the blocklist, then
  pins the Client's DNS to the vetted IPs via reqwest `resolve`/`resolve_to_addrs`
  so the connect target is exactly the checked target — closing the
  DNS-rebinding TOCTOU (TM-P2-05). `allow_private` per connection is the only
  escape. An unresolvable host fails closed at request time (`SsrfBlock::
  Unresolvable` → `StepStatus::Unresolvable`, D-13); boot only warns (the
  02-01 corrected fact is preserved — Phase 1's `caldav.example.com` config test
  still passes).
- **Redirects are never followed by the transport.** The pinned Client uses
  `Policy::none()`; `discovery` inspects a well-known `Location` itself, follows
  only same-host redirects (re-pinned through the SSRF guard), and reports a
  cross-host `Location` as `ProxyTrap` rather than following it (TM-P2-07).
  Discovered hrefs (e.g. iCloud's cross-host calendar-home-set) resolve against
  the URL that answered and are re-pinned.
- **Proactive Basic auth via reqwest's own header builder.** `base64` is not a
  direct dependency, so the single sanctioned `SecretString::expose()` call site
  (Task 2's, per 02-01's note) builds the header with
  `RequestBuilder::basic_auth(username, Some(password.expose()))` — the password
  only ever enters the `Authorization` header, never a `detail`/log/Debug string
  (TM-P2-06). Tests assert no password substring in any printed step report.
- **quick-xml plain `Reader::from_str`, not `NsReader`.** `QName::local_name()`
  splits only at the first `:`, so NsReader's Clark-notation `{uri}` resolution
  would leave `href` unprefixed and break `local_name()` matching; the plain
  reader keeps `d:href` → `local_name()` → `href`. PROPFIND is a non-standard
  method, built with `http::Method::from_bytes(b"PROPFIND")`.
- **`cargo fmt` after writing, before committing**, kept both gate commits
  clean; clippy-driven refactors (redundant closure, `filter_map`→`filter`+
  `flat_map`, `manual_flatten`, two `collapsible_if`→let-chain in main.rs) are
  cosmetic and confined to the new code.

## Lessons

- **A step-result model needs transport statuses distinct from HTTP statuses.**
  Splitting `Unresolvable`/`Connect`/`Timeout` from `AuthFailed`/`Forbidden`/
  `NotFound`/`ProxyTrap`/`ServerQuirk` is what lets `caldav-test` tell the user
  "the host didn't resolve / timed out" vs "the server rejected the credentials"
  — the two failures that look identical to a naive `Result<_, String>`.
- **Cross-host href resolution is the iCloud pattern, and it needs re-pinning.**
  Resolving a discovered href against the URL that answered (then running the
  *new* host through the SSRF guard before connecting) is what makes the
  discovery chain both correct for iCloud and safe under TM-P2-05/07.
- **The inline lint tool parses without `--edition 2024`** and floods `async
  fn` E0670 false positives on every Rust edit; cargo itself is the source of
  truth — verify with real `cargo test`/`cargo clippy` runs, not the lint echo.
  Let-chains (`if a && let Some(x) = .. && b`) are valid in this edition-2024
  crate even though the linter claims otherwise.
- **Declaring a dependency is not the same as wiring it.** `webpki-roots` being
  in `Cargo.toml` does not make reqwest use it as the root store; recording the
  gap honestly (deferred to Phase 7) is better than implying zero-system-certs
  TLS already works.
- **Fixture hostnames interact with the resolver.** `localhost` resolves to
  `127.0.0.1` only here (clean single-address target); `google.localhost`
  resolves to `::1` + `127.0.0.1`, so those fixtures set `allow_private = true`
  and rely on hyper's multi-address fallback to reach the wiremock listener
  bound to `127.0.0.1:0`.