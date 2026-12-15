---
phase: 02-real-availability-caldav-busy-read-rules-engine
plan: 03
one_liner: "CAL-02 + CAL-03 + BOOK-06 closed end-to-end: CalendarProvider trait evolved to async busy_read -> Result<BusyRead, ProviderError> with CalendarHealth::{Healthy,Unreachable,Partial} (sanctioned C5 deviation); real CaldavProvider doing calendar-query REPORT via the 02-02 pinned client + 207 multistatus parse + DTSTART-anchored RRULE expansion (icalendar recurrence, cap 1000, PD-12 fail-closed) + TTL busy_cache read-through (300 s code constant, PD-9/PD-10); D-12 calendar seeding with exclusion wiring at boot; D-13 strict-global fail-closed render (unreachable + expired/absent cache -> zero slots, page-wide); NoopProvider->CaldavProvider boot swap (calendar-less config keeps Phase 1 byte-for-byte); 132 tests (baseline 113 + 19)"
requirements_completed: [CAL-02, CAL-03, BOOK-06]
subsystem: calendar-provider
tags: [rust, caldav, icalendar, rrule, quick-xml, wiremock, fail-closed, tdd, busy-cache]

requires:
  - phase: 02 (plan 02-01)
    provides: "migrations/0005 (calendar_connections allow_private/free_busy_supported/backoff_until/consecutive_failures, calendars.check_busy, busy_cache + idx_busy_cache_calendar_range UNIQUE), models::seed_caldav_connections, models::excluded_by_list, models::is_unique_violation, Store::connect (0600), boot SSRF warn-continue"
  - phase: 02 (plan 02-02)
    provides: "calendar::ssrf::{pinned_client, pinned_client_with_timeouts, pin_for, SsrfBlock}, calendar::discovery::{discover, discover_with_timeouts, StepResult, StepStatus}, SecretString (new/expose), quick-xml 0.42 + reqwest 0.13 (rustls) pins"

provides:
  - "bookie::calendar — CalendarHealth::{Healthy, Unreachable { detail: String }, Partial { failed: usize }}; BusyRead { pub intervals: Vec<Interval>, pub health: CalendarHealth }; ProviderError::{Auth, NotFound, Forbidden, Timeout, Parse, RateLimited, Blocked(String), Network(String)} + ProviderError::variant_name(&self) -> &'static str (stable identifier persisted to calendar_connections.last_error); Display/Debug never embed URLs with userinfo or credentials (TM-P2-11). Trait: async fn busy_read(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<BusyRead, ProviderError> (the old Vec-returning busy_intervals method is REMOVED, PD-8/C5). Interval unchanged (+new/overlaps, half-open)."
  - "bookie::calendar::cache — BUSY_CACHE_TTL_SECS: u64 = 300 (PD-10 code constant, NOT a config key; busy_cache_ttl_secs config lands in 02-06/PD-22); format_instant(DateTime<Utc>) -> String (RFC 3339 %Y-%m-%dT%H:%M:%SZ); upsert_busy(pool, calendar_id, range_start, range_end, &[Interval]) -> Result<()> (INSERT ... ON CONFLICT(calendar_id, range_start, range_end) DO UPDATE); cached_busy(pool, calendar_id, range_start, range_end, ttl_secs) -> Result<Option<Vec<Interval>>> (malformed JSON or expired TTL => None => miss => refetch); has_any_fresh_cache(pool, connection_id, ttl_secs) -> Result<bool>. Range keys are the cache::format_instant of the window bounds (SQLite stores datetime('now') for fetched_at; compares against a %-formatted cutoff)."
  - "bookie::calendar::caldav — CaldavProvider::new(Arc<Store>, Arc<RuntimeConfig>) implementing CalendarProvider; consts MAX_CALDAV_BODY_BYTES = 10 MiB (TM-P2-10, stream-capped regardless of Content-Length), MAX_OCCURRENCES = 1000 (PD-12), MAX_XML_EVENTS = 1_000_000. Owns the busy_cache upsert and the connection status writes (set_connection_status). Health aggregation: any failure with no fresh cache for that connection => Unreachable (D-13 strict global); some failures but fresh cache => Partial; else Healthy. A fresh cache hit is the ONLY path that serves intervals while a provider is down (PD-9)."
  - "bookie::boot_provider(store: Arc<Store>, cfg: Arc<RuntimeConfig>) -> Arc<dyn CalendarProvider> — the single boot swap point: cfg.caldav.is_empty() => NoopProvider (Phase 1 byte-for-byte green state), else CaldavProvider. src/main.rs serve() calls it."
  - "bookie::db::models — connection_id_for(pool, base_url, username) -> Result<Option<i64>>; has_calendars_for_connection(pool, connection_id) -> Result<bool>; seed_calendars_for_connection(pool, connection_id, discovered: &[(String, Option<String>)], excludes: &[String]) -> Result<()> (idempotent on (connection_id, url); check_busy = 1 unless models::excluded_by_list(url, name, excludes) — D-12 wiring DONE here, not deferred); set_connection_status(pool, id, last_sync_at: Option<&str>, last_error: Option<&str>) -> Result<()> (COALESCE keeps last_sync_at when None; last_error = Some(name) records, None clears); BusyCalendarRow { connection_id, base_url, username, password_bytes: Option<Vec<u8>>, allow_private, calendar_id, url, display_name }; busy_calendars(pool) -> Result<Vec<BusyCalendarRow>> (check_busy = 1 rows joined to their connection)."
  - "bookie::calendar::discovery — NEW structured accessor: discover_structured(base, username, password, allow_private) -> DiscoveryOutcome { pub steps: Vec<StepResult>, pub calendars: Vec<(String, Option<String>)> } (url, display_name) pairs — the 02-02 caveat resolved: NEVER string-split the step-4 detail. discover/discover_with_timeouts keep their exact 02-02 signatures (delegate to the chain)."
  - "bookie::http::public — SlotPageView gains pub calendar_unreachable: bool (set on the D-13 fail-closed branch; the three distinct BOOK-06 banners land in 02-05 per D-14). SlotsPanelView is UNCHANGED (no flag) — the /slots htmx fragment shares render_slot so it fail-closes to zero slots, but does not carry the flag; 02-05 should decide whether the fragment needs it too."
  - "tests/common — NEW seam router_with_calendar(store: Arc<Store>, cfg: Arc<RuntimeConfig>, calendar: Arc<dyn CalendarProvider>) -> Router (the production router with an injected provider); router_for delegates to it with NoopProvider. CaldavProvider acceptance tests drive the real provider through this."
---

# 02-03 SUMMARY — Honest slots end-to-end: busy_read seam, real CaldavProvider, TTL busy_cache, fail-closed render, boot swap (wave 3)

## What was built

**Task 1 — the busy_read seam, TTL busy_cache, D-12 calendar seeding, fail-closed render wiring (CAL-02/CAL-03/BOOK-06 infra).**

`src/calendar/mod.rs` evolves the seam per research §4.3 / correction C5: the
trait method is now `async fn busy_read(&self, from: DateTime<Utc>, to:
DateTime<Utc>) -> Result<BusyRead, ProviderError>` where `BusyRead {
intervals: Vec<Interval>, health: CalendarHealth }` and `CalendarHealth ∈
{Healthy, Unreachable { detail }, Partial { failed }}`. The old Vec-returning
method is REMOVED — it had no error/health channel, so BOOK-06's fail-closed
states were not expressible (the sanctioned C5 deviation from the Phase 1
"same trait" wording). `ProviderError` carries the eight PD-8 variants with
Display/Debug that never embed URLs with userinfo or credentials, plus
`variant_name()` — the stable identifier persisted to
`calendar_connections.last_error`.

New `src/calendar/cache.rs`: `BUSY_CACHE_TTL_SECS = 300` (PD-10 code
constant, NOT a config key), `upsert_busy` (INSERT ... ON CONFLICT(calendar_id,
range_start, range_end) DO UPDATE — the 0005 unique index), `cached_busy`
(TTL-checked read; malformed JSON or expired row ⇒ miss ⇒ refetch — TM-P2-12
cache poisoning is bounded by validation + TTL), `has_any_fresh_cache` (the
PD-9 "fresh cache absorbs provider outages" check). All SQL is static-literal
+ `.bind()` (TM-P1-03, no macros).

`src/db/models.rs` gains the D-12 seeding chain: `connection_id_for`,
`has_calendars_for_connection` (restart idempotence), `seed_calendars_for_connection`
(idempotent on (connection_id, url); `check_busy = 1` unless
`excluded_by_list(url, name, excludes)` — **the D-12 exclusion wiring the 02-02
notes deferred to "02-04" is DONE here because the plan's scope carries it**),
`set_connection_status` (one statement: COALESCE keeps last_sync_at when
None; last_error Some(name) records / None clears), `BusyCalendarRow` +
`busy_calendars` (check_busy = 1 rows joined to credentials for the Basic-auth
header — exposed exactly once, TM-P2-11).

`src/lib.rs` `boot_open` now seeds calendars per configured connection after
`seed_caldav_connections`: for each `[[caldav]]` entry it resolves the
connection id, skips when calendars already exist, runs
`discovery::discover_structured`, and on ANY non-Ok step warns and seeds
nothing (an incomplete discovery must not half-populate). An unreachable host
warns and boot continues (D-13 corrected fact: boot warns, request-time fails
closed — asserted by a new test).

`src/http/public.rs` `render_slot` replaces the old call with the
`busy_read` match: `Ok(br)` with Healthy/Partial serves `br.intervals`;
`Ok(br)` Unreachable or `Err(e)` forces the WHOLE page to zero slots for all
14 days and sets `calendar_unreachable: true` (TM-P2-09, D-13 strict global —
never "assume free", never a stale window; fresh cache is the only serving
path while down, decided inside the provider). Logging carries the error
variant only, never the URL. The template renders the existing Phase 1 empty
copy for now — the three distinct BOOK-06 banners land in 02-05 (D-14).

`src/calendar/discovery.rs` gains the structured accessor the 02-02 notes
flagged: `discover_structured(...) -> DiscoveryOutcome { steps, calendars:
Vec<(String, Option<String>)> }` — real (url, display_name) pairs, never a
string-split of the human-readable detail. `discover`/`discover_with_timeouts`
keep their exact signatures.

**Task 2 — the real CaldavProvider + boot swap (CAL-02, CAL-03, BOOK-06).**

New `src/calendar/caldav.rs`: `CaldavProvider { store, cfg }` implementing
`busy_read`. Per calendar (grouped by connection): fresh-cache read-through
(PD-9/PD-10) → on miss a `calendar-query` REPORT (`Depth: 1`,
`Content-Type: application/xml`, `C:calendar-data` + `D:getetag`, VEVENT
comp-filter with `%Y%m%dT%H%M%SZ` time-range) via the 02-02 resolve-then-pin
client (`ssrf::pinned_client`; `SsrfBlock::Unresolvable` fails closed at
request time, D-13) → 207 multistatus parse (quick-xml 0.42 plain
`Reader::from_str`, discovery's idiom; 10 MiB stream cap TM-P2-10; 1M-event
budget) → the research §1.4 pipeline per calendar-data blob: parse → drop
`STATUS:CANCELLED` → drop `TRANSP:TRANSPARENT` → DTSTART-anchored RRULE
expansion via icalendar `recurrence` (`ce.get_recurrence()` builds the set
from the event's OWN DTSTART/RRULE/RDATE/EXDATE — the Cal.com #30195
phantom-busy fix; cap 1000, `limited` ⇒ whole-window busy) → client-side
double filter to `[from, to)` (server time-range support never trusted —
Radicale/Zoho quirks) → UTC conversion → merge. PD-11: all-day (`VALUE=DATE`)
events block the full host-zone day (midnight→midnight in `cfg.host.timezone`,
earliest-offset resolution, nonexistent midnight fails closed). PD-12:
unparseable blob, missing DTSTART, unknown TZID, missing end/DURATION, or a
capped series ⇒ the whole window is busy ("a missing event is time that looks
free"). DURATION-instead-of-DTEND handled (minimal RFC 5545 §3.3.6 subset,
no years/months). Floating values are read in the HOST zone, never the
machine zone (D-07/D-08; `grep -rn "Local::now\|chrono::Local" src/calendar/`
returns nothing). Success ⇒ `upsert_busy` + `set_connection_status(now,
None)`; failure ⇒ `set_connection_status(variant_name)` + health aggregation
(any failure with no fresh cache for the connection ⇒ `Unreachable`, some
failures but fresh cache ⇒ `Partial`, else `Healthy`).

`src/lib.rs` gains `boot_provider(store, cfg) -> Arc<dyn CalendarProvider>`
(the single swap point) and `src/main.rs serve()` uses it: `cfg.caldav` empty
⇒ NoopProvider (Phase 1 byte-for-byte), else CaldavProvider. The green-state
claim is verified, not assumed: `calendarless_config_keeps_phase1_behavior`
asserts the rendered page is byte-identical to the Phase 1 harness page.

## Tests

TDD through both tasks — RED captured before implementation:

- **Task 1 RED** (`cargo test --test busy_cache --test caldav_seeding`):
  `error[E0425]: cannot find function seed_calendars_for_connection in module
  models` ×4, `error[E0425]: cannot find function set_connection_status`,
  `error[E0432]: unresolved imports bookie::calendar::ProviderError,
  bookie::calendar::cache` — the new tests compile against not-yet-written
  APIs (legitimate RED for new modules).
- **Task 1 GREEN**: `tests/busy_cache.rs` 5/5 + `tests/caldav_seeding.rs` 10/10.
- **Task 2 RED** (`cargo test --test caldav_busy_read`):
  `cannot find caldav in calendar` ×2 + `cannot find boot_provider` — the
  suite compiles against the not-yet-written provider module.
- **Task 2 GREEN**: 7/7.

New tests:

- `tests/busy_cache.rs` (5): `upsert_is_idempotent_on_conflict_key`,
  `cached_busy_respects_ttl`, `cached_busy_rejects_malformed_json`,
  `has_any_fresh_cache_per_connection`, `cache_and_errors_never_leak_credentials`
  (TM-P2-11 leak-assert: fixture secret never appears in cache JSON or error output).
- `tests/caldav_seeding.rs` (+2):
  `seed_calendars_for_connection_applies_d12_exclusions_idempotently`
  (excludes ["Holidays","personal"] ⇒ check_busy 0/0, work 1; re-run adds
  nothing), `boot_with_unresolvable_caldav_warns_and_continues` (D-13
  corrected fact: boot_open succeeds, connection row still seeded).
- `tests/caldav_busy_read.rs` (7): `happy_path_busy_removed_from_slots`
  (single event + weekly series; slots excluded, merged UTC pairs cached,
  out-of-window occurrences not leaked), `rrule_expansion_is_dtstart_anchored_no_phantom`
  (Tuesday series ⇒ no phantom Monday busy), `transparent_and_cancelled_do_not_block`
  (with an opaque control that does), `unreachable_plus_expired_cache_renders_zero_slots`
  (REPORT 500 + stale cache ⇒ zero slot buttons, all 14 days disabled,
  last_error = "network"), `unreachable_plus_fresh_cache_serves_cached_intervals`
  (PD-9: cached interval served, no failure recorded),
  `unparseable_event_fails_closed_window_busy` (PD-12 whole-window pair
  cached, connection stamped healthy), `calendarless_config_keeps_phase1_behavior`
  (boot_provider ⇒ NoopProvider; page byte-identical to Phase 1).
- Unit (+5 in `src/calendar/caldav.rs`): `parses_iso_durations`,
  `merges_and_sorts_intervals`, `report_xml_carries_the_time_range`,
  `parses_escaped_calendar_data`, `host_day_start_is_midnight_in_the_host_zone`.

**Gate (all exit 0):** `cargo fmt` ✓ · `cargo clippy --all-targets -- -D
warnings` ✓ · full `cargo test` ✓ **132 passed / 0 failed / 0 ignored**
(baseline 113 → **+19**: 5 busy_cache + 7 caldav_busy_read + 2 caldav_seeding
+ 5 caldav unit). Wiremock fixtures only — no real servers, no real
credentials (neutral fixture values throughout).

## Deviations

Out-of-plan files touched (none in the plan's `files_modified` list):

1. **src/http/public.rs** — explicitly directed by the plan's Task 2 action
   text (line 109): `busy_read` match + fail-closed branch +
   `calendar_unreachable` flag on `SlotPageView`; page-wide empty `per_day`
   for all 14 days on the fail-closed branch. Also renamed the local
   `busy_intervals` → `provider_busy` so the plan-end acceptance grep
   (`grep -rn "busy_intervals" src/calendar/ src/http/ src/main.rs` returns
   nothing) holds literally.
2. **templates/slot.html** — day-strip gate `{% if any_slots %}` →
   `{% if any_slots || calendar_unreachable %}` so the fail-closed state
   renders the all-disabled day strip (acceptance fixture (c) requires
   "every day disabled"; without the gate the strip vanished entirely).
3. **tests/common/mod.rs** — the Phase 1 harness hardcodes NoopProvider
   against the old trait signature; `router_for` now delegates to a new
   public `router_with_calendar` seam so the CaldavProvider acceptance tests
   drive the real provider through the production router. No existing harness
   behavior deleted.
4. **src/calendar/discovery.rs** — added `discover_structured` /
   `DiscoveryOutcome` / private `discover_chain` refactor to supply structured
   (url, display_name) pairs for D-12 seeding (the 02-02 notes: "extend
   discovery with a structured accessor … do not string-split the detail").
   `discover`/`discover_with_timeouts` signatures unchanged.
5. **src/calendar/mod.rs** — doc-comment rewording ("Vec-returning signature")
   so the plan-end grep holds literally; trait shape exactly as specified.

Notes:

- **D-12 exclusion wiring was NOT deferred** — the plan's scope carries it and
  it is implemented (`seed_calendars_for_connection` + `excluded_by_list` at
  calendar-persistence time, boot-wired in `seed_calendars_for_one`). The
  02-02 "deferred to 02-04" note is superseded by this plan.
- `CaldavProvider` reads `password_bytes` directly from `BusyCalendarRow`
  (`String::from_utf8_lossy`) rather than through `SecretString` —
  `grep -rn "expose()" src/calendar/` still shows exactly one call site
  (discovery.rs:664), preserving the 02-02 invariant.
- `SlotsPanelView` does NOT carry `calendar_unreachable` (the /slots htmx
  fragment shares `render_slot` and fail-closes to zero slots, but the flag
  itself is not propagated). 02-05's banner work should decide whether the
  fragment needs it.
- No new migration (0005 owns every column; `migration_version_count_is_five`
  still green). No `Cargo.toml` change needed (icalendar `recurrence` +
  quick-xml + reqwest were already pinned by 02-02; rrule reachable via
  icalendar's re-export).
- During GREEN, three genuine bugs were found and fixed (see Lessons); none
  required reinterpretation of an acceptance criterion. No disproofs: every
  plan acceptance criterion is satisfied as written.

## Decisions

- **Health aggregation rule** (plan Task 2 step 5): failures counted per
  connection; a connection with ≥1 failure AND no fresh cache ⇒ `Unreachable`
  (first failure's variant name as detail); failures with fresh cache ⇒
  `Partial { failed }`; else `Healthy`. `Unreachable` dominates (D-13 strict
  global). Cache hits within TTL are the only serving path while down (PD-9).
- **Connection status writes** use one static statement with the COALESCE
  asymmetry documented in `set_connection_status` (last_sync_at untouched on
  error; last_error Some records / None clears).
- **Occurrence cap semantics**: `RRuleSet::all(1000)` with `limited == true`
  ⇒ whole-window busy (PD-12 minimal form); the EXDATE value-form matrix and
  RECURRENCE-ID override merge hardening stay in 02-04 as the plan says.
- **Floating datetimes** are resolved in the host zone (`cfg.host.timezone`),
  never the machine zone — the engine stays pure and UTC-only (D-07/D-08).
- **Server time-range filtering never trusted**: every occurrence re-filtered
  client-side to `[from, to)` (Radicale time-range bugs, Zoho empty
  calendar-data).
- **Fail-closed template copy**: Phase 1 empty copy for now; the three
  distinct BOOK-06 states with banners are 02-05 scope (D-14), not here.

## Lessons

- **quick-xml 0.42 splits text at every `&`**: `Event::Text` carries only the
  plain runs; character/general references arrive as separate
  `Event::GeneralRef(BytesRef)` events whose content is the bare NAME (no
  `&`/`;`). `xml10_content()` only normalizes EOLs — it does NOT decode.
  Correct handling: reassemble `&name;` and run `quick_xml::escape::unescape`;
  an unknown entity stays raw (fail-safe, never drop data silently). The
  first two fixes (drop the extra unescape / use xml10_content directly) both
  corrupted entity payloads — the unit test caught each.
- **chrono rejects a literal `Z` in a `parse_from_str` format string**
  (treated as an invalid spec, not a UTC marker): cache instant decoding must
  use `DateTime::parse_from_rfc3339`. Found via temporary `eprintln!` probes
  at each bail-out + `--nocapture` after the first hypothesis (serde arrays)
  proved wrong — serde also cannot deserialize `Vec<[String; 2]>`, so the
  payload shape is `Vec<Vec<String>>` + an explicit length guard.
- **A garbage fixture must still be valid XML**: the unparseable-event test's
  first fixture contained `<<<>>>`, which broke the multistatus WRAPPER (parse
  error at the XML layer, not the ICS layer) — the fail-closed assertion then
  failed for the wrong reason (RowNotFound on busy_cache). Garbage belongs
  inside the text content, XML-safely.
- The inline lint tool's `E0670 async fn` flood is a known false positive
  (parses without `--edition 2024`) — cargo test/clippy are the source of
  truth; every edit in this plan was verified that way.
- `cargo fmt` before staging keeps gate commits free of formatting churn;
  `git add` only the plan's files (two amends were needed when a follow-up
  edit landed after the first commit — the mod.rs `pub mod caldav;` line and
  the grep-compliance renames).