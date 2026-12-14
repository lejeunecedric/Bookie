# Phase 2 Research: Real Availability — CalDAV Busy Read + Rules Engine

**Researched:** 2026-12-14
**Phase:** 02-real-availability-caldav-busy-read-rules-engine
**Requirements addressed:** CAL-01, CAL-02, CAL-03, CAL-07, AVAIL-02, AVAIL-04, BOOK-06, SEC-02, SEC-04
**Method:** live crates.io / docs.rs / RFC verification (all dates below = 2026-12-14 unless stated), local compilation probes on rustc 1.99.1, and cross-checks against `.planning/research/` (verified 2026-11-20, re-verified here for drift).

---

## Executive Summary

Phase 2 is implementable with the existing seams — the `CalendarProvider` trait, the pure availability engine, the migration-0004 schema, and `SecretString` all hold up. But four things must change or be decided that the context docs understate:

1. **The provider trait cannot express BOOK-06 as written.** `busy_intervals(&self, from, to) -> Vec<Interval>` (src/calendar/mod.rs:35) has no error/health channel, so "unreachable vs healthy-but-busy vs rules-exclude" is not representable. The signature must evolve (e.g. `Result<BusyRead, CalError>` or an enum carrying `intervals + health`).
2. **reqwest 0.13 renamed its TLS feature.** STACK.md's `features = ["rustls-tls"]` (STACK.md:31, :96) no longer exists — it is `rustls` since v0.13.0, rustls is now the *default* backend, and the default crypto provider is aws-lc-rs (C toolchain/cmake needed for musl builds — a DEPLOY-01 concern). Custom methods (`PROPFIND`/`REPORT`) still work via `Method::from_bytes`; `ClientBuilder::resolve`/`dns_resolver` exist for SSRF pinning.
3. **The `ipaddr` crate is dead** (all versions yanked, 2018) and **std-only IP classification is insufficient** on rustc 1.99.1 (verified by compilation): `is_link_local`/`is_global` are unstable, stable `Ipv4Addr::is_private()` misses 169.254/16 and 100.64/10, and v4-mapped IPv6 bypasses `is_loopback`. Use a small hand-rolled CIDR table (no dep) or `ipnetwork` 0.21.1 (zero required runtime deps).
4. **icalendar 0.17.17's `recurrence` feature is the right RRULE engine** and is DTSTART-anchored by construction (`get_recurrence()` builds an `rrule::RRuleSet` from the event's own DTSTART/RRULE/RDATE/EXDATE — structurally avoiding the Cal.com #30195 phantom-occurrence bug). It pulls `rrule` 0.14 whose `Tz` is a `chrono_tz::Tz` wrapper — same tz stack as the app, no `time` crate. `RRuleSet::all(limit)` returns a `limited` flag → native occurrence caps. The feature is NOT yet enabled in Cargo.toml (line 43 has only `chrono-tz`).

The protocol strategy is settled by PITFALLS 4/8 and re-verified here: **`calendar-query` REPORT + client-side RRULE expansion + client-side filtering is the only universal path** (RFC 4791 §7.4 says servers MUST expand recurrences for time-range filtering, but real servers — Radicale, Zoho, iCloud — deviate); `free-busy-query` is "REQUIRED" per RFC 4791 §7.10 yet unimplemented by Google and 400-returning on iCloud → opportunistic fast-path with a per-connection capability flag, never a dependency. Fail-closed is a product promise: unreachable + expired cache ⇒ zero slots ⇒ the UI-SPEC's "calendar unavailable" state, with htmx self-heal polling.

---

## 1. Protocol Surface

### 1.1 CalDAV discovery chain (CAL-01)

The `bookie caldav-test` CLI (D-10) runs this chain and reports **step-level results**:

| Step | Request | Expected | Failure semantics to report |
|---|---|---|---|
| 0. Base URL normalize | — | — | Unparseable URL / non-http(s) scheme / private-IP rejected by SSRF guard (unless opt-in) |
| 1. Well-known | `GET/PROPFIND https://host/.well-known/caldav` (RFC 6764) | 301/302 → real DAV endpoint, **or** 404 → user URL *is* the DAV endpoint (escape hatch: "paste full calendar-home URL") | 401 → "auth required at discovery" (OpenCloud/Radicale proxies return 401 *before* the redirect — PITFALLS.md:244); 30x without Location / redirect loop → "broken proxy config"; scheme/port must be preserved on redirect, credentials sent only to the same host |
| 2. Principal | `PROPFIND` Depth 0 on DAV root, props: `current-user-principal` | 207 with principal href | 401 → bad credentials (the #1 real-world failure; never retry-loop, report once); 403 → auth OK but forbidden; 404 → wrong path (trailing-slash sensitivity: `/remote.php/dav` vs `/remote.php/dav/` — Nextcloud PR #46079); 411/405/501 → server/proxy quirk |
| 3. Calendar home | `PROPFIND` Depth 0 on principal, props: `calendar-home-set` | 207 with home href | **Resolve the href against the URL that answered** — iCloud's home lives on `pNN-caldav.icloud.com`, a *different host* than the discovery endpoint (PITFALLS.md:250); 404 → home not published |
| 4. Calendar list | `PROPFIND` Depth 1 on home | 207 with child collections | Filter: `resourcetype` contains `calendar` AND `supported-calendar-component-set` contains `VEVENT` — skip birthday/contact/reminder collections (classic source of nonsense busy time, PITFALLS.md:254); per-collection 403/404 → report, don't abort whole chain |
| 5. (optional) capability probe | `PROPFIND` props: `supported-report-set` | report set per calendar | Record per-calendar: does it support `calendar-query`? `free-busy-query`? `sync-collection`? |

**Cross-cutting rules (all steps):**
- **Send `Authorization: Basic` proactively on every request** — never rely on 401-challenge retry; Nextcloud and header-stripping proxies punish it (PITFALLS.md:244, 251).
- Trailing-slash normalization on the base URL, deliberately.
- Timeouts per step (connect + read), reported as "network/timeout" distinct from HTTP-status failures.
- Step-level result model for the CLI: `{step, url, status: Ok|AuthFailed|NotFound|Forbidden|Timeout|ProxyTrap|..., detail, resolved_url}` — the Phase 6 web "test button" (deferred) reuses the same chain.
- `Depth` header: 0 for steps 2–3, 1 for step 4. RFC 6764 verified: "Clients MUST handle HTTP redirects on the .well-known URI" (https://www.rfc-editor.org/info/rfc6764/, 2026-12-14). RFC 6764 also defines DNS SRV `_caldavs._tcp` discovery — **out of scope** for Bookie v1 (config-driven URLs), noted for completeness.

### 1.2 Busy read: `calendar-query` REPORT (CAL-02, primary path)

One REPORT per calendar collection per refresh window:

```xml
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop>
    <D:getetag/>
    <C:calendar-data/>
  </D:prop>
  <C:filter>
    <C:comp-filter name="VCALENDAR">
      <C:comp-filter name="VEVENT">
        <C:time-range start="20261214T000000Z" end="20261221T000000Z"/>
      </C:comp-filter>
    </C:comp-filter>
  </C:filter>
</C:calendar-query>
```

Response: 207 Multi-Status; per resource a `D:response` → `D:propstat` → `D:prop` with `D:getetag` + `C:calendar-data` (raw VEVENT/VCALENDAR text, possibly with VTIMEZONE). Headers: `Depth: 1` explicit; `Content-Type: application/xml`; `Prefer: return=minimal` is a *write*-side concern (Phase 5), not needed here.

**The universal-strategy rule (PITFALLS 4 + 8, re-verified):** RFC 4791 §7.4 states "Servers MUST expand recurring components to determine whether any recurrence instances overlap a specified time range when time range filtering is used in reports" (https://datatracker.ietf.org/doc/rfc4791/, 2026-12-14) — but real servers deviate:
- **Radicale**: vdirsyncer docs claim no time-range support (https://vdirsyncer.pimutils.org/en/latest/tutorials/radicale.html); Radicale 3.x release notes show *ongoing* time-range filter fixes (whole-day DURATION treated as zero-length, VALARM offsets, VTODO semantics — https://github.com/Kozea/Radicale/releases). Do **not** hardcode "Radicale ignores time-range"; the point is server-side filtering cannot be trusted.
- **Zoho**: returns hrefs but **empty `calendar-data`** → follow-up `calendar-multiget` or per-resource `GET` required.
- **Zimbra**: plain `GET` on objects breaks where multiget works.
- Convergence of calsdk/omnical/python-caldav: **calendar-query + client-side expansion is the approach that works everywhere**.

Therefore Bookie's pipeline is: REPORT with time-range filter → parse every returned VEVENT → **client-side expand RRULEs anchored at each event's own DTSTART** → **client-side filter to the requested window** (double safety: even a well-behaved server's window may differ by seconds/timezone) → merge into `Vec<Interval>` (UTC). Fallback chain per connection, with cached capability flags: `calendar-query` → (empty calendar-data) `calendar-multiget`/`GET` → fail-closed.

**Event-level busy semantics (client-side, RFC 5545 + RFC 4791 §7.10):**
- Only `TRANSP:OPAQUE` **or absent** TRANSP blocks. `TRANSP:TRANSPARENT` never blocks (out-of-office/all-day on some setups).
- `STATUS:CANCELLED` events do not block.
- All-day events (`DTSTART;VALUE=DATE`): block the full day — see Open Questions #6 for the zone choice.
- Events with `DURATION` instead of `DTEND`: end = DTSTART + DURATION.
- Unparseable VEVENT/RRULE: fail-closed → treat as covering the whole window (see Open Questions #5) — a missing event is time that *looks* free (PITFALLS.md:89).

### 1.3 `free-busy-query`: opportunistic fast-path only (CAL-02)

- RFC 4791 §7.10: "Support for the CALDAV:free-busy-query REPORT is REQUIRED"; response is a `VFREEBUSY` with `FREEBUSY` properties (`dtstart/duration` or `dtstart/dtend`, UTC); only OPAQUE/absent-TRANSP VEVENTs count (https://datatracker.ietf.org/doc/rfc4791/, 2026-12-14).
- Reality: **Google's CalDAV explicitly does not implement it** (their dev docs: "All reports except free-busy-query are implemented" — PITFALLS.md:81); **iCloud returns 400** (empirically confirmed 2026, cjarnesen/icloud-caldav-freebusy — PITFALLS.md:81).
- Design: try `free-busy-query` **once per connection**; on success cache a capability flag (persist in `calendar_connections` or in-memory per boot) and use VFREEBUSY for subsequent window fetches (one cheap request, no RRULE expansion needed — the server expanded). On 4xx/5xx → mark unsupported, fall back to `calendar-query` permanently for that connection. It is never a hard dependency and never triggers fail-closed by itself (absence just means the slower path).
- VFREEBUSY parsing: `icalendar` crate parses VCALENDAR components — verify VFREEBUSY support; if absent, hand-parse the `FREEBUSY:` property (small, fixed format).

### 1.4 RRULE expansion on read (CAL-02, Pitfall 8 — note: PITFALLS.md:173, *not* Pitfall 6 which is rate limiting)

**Engine: `icalendar` 0.17.17 `recurrence` feature → `rrule` 0.14.** Verified live (crates.io API 2026-12-14):
- Feature map: `recurrence = ["dep:rrule", "chrono-tz", "dep:thiserror"]`; deps include `rrule ^0.14` (optional), `chrono-tz ^0.10` (optional).
- `EventLike::get_recurrence()` "**Builds an `rrule::RRuleSet` from `DTSTART`, `RRULE`, `RDATE`, and `EXDATE`**" (https://docs.rs/icalendar/latest/src/icalendar/recurrence.rs.html, 2026-12-14) → **DTSTART-anchored by construction**, which is exactly the Pitfall-8 fix (Cal.com #30195: seeding expansion at the *query range* start produced a phantom Monday busy block for a Tuesday event — PITFALLS.md:176).
- `RRuleSet::all(limit)` returns `{dates, limited: bool}` → **native occurrence cap** (cap ~400–1000 per event per window; `limited == true` ⇒ pathological series ⇒ fail-closed handling).
- `rrule` 0.14 `Tz` is "a wrapper around `chrono_tz::Tz`" (https://docs.rs/rrule/0.14.0/rrule/enum.Tz.html, 2026-12-14) → **same tz stack as Bookie (chrono + chrono-tz), no `time` crate anywhere** — satisfies the STACK.md compatibility rule.
- "All the generated recurrence will be in the same time zone as the `dt_start` property" (https://docs.rs/rrule/0.14.0/rrule/) → occurrences keep host-local wall-clock semantics across DST; convert each to UTC for `Interval`.
- TZID resolution is limited to IANA zones known to chrono-tz (rrule crate docs). **Unknown/missing VTIMEZONE mapping is an open question** (Open Questions #5): an event with `TZID=Custom/Weird` cannot be resolved → fail-closed window-busy, not silent skip.

**EXDATE value-form matching (Pitfall 8):** EXDATE may be `DATE` (20261214), `DATE-TIME` (20261214T090000Z), floating, or TZID-qualified; a form mismatch vs DTSTART "silently never matches" (PITFALLS.md:176). Since `get_recurrence()` parses these from icalendar `Property` values, the planner must add fixtures proving each form removes exactly the right occurrence (and that DATE-form EXDATE on a DATE-TIME series is handled per RFC 5545 semantics — typically matching the calendar day).

**RECURRENCE-ID / RDATE overrides:** separate VEVENTs with the same UID + `RECURRENCE-ID` replace (or add, with RDATE) series occurrences. `rrule` does **not** merge overrides — Bookie implements the merge: group VEVENTs by UID; the master (no RECURRENCE-ID) expands; override instances replace the matching occurrence (match by occurrence start; `RANGE=THISANDFUTURE` semantics per RFC 5545). icalendar exposes RECURRENCE-ID via `EventLike::recurrence_id` / `Component::property_value("RECURRENCE-ID")` (https://docs.rs/icalendar/0.17.17/icalendar/trait.EventLike.html).

**TRANSP/EXDATE/caps pipeline order (recommended):** parse → drop CANCELLED → drop TRANSPARENT → expand (capped) → apply EXDATE/RDATE/RECURRENCE-ID overrides → filter to window → convert to UTC intervals → merge/sort.

### 1.5 ETag / sync-token handling for cache invalidation (CAL-03 support)

- `D:getetag` is requested alongside `calendar-data` in the REPORT (per-event ETag — also future-proofs Phase 5 write-back, CAL-05, where stored href+etag are load-bearing).
- **Phase 2 does not need `sync-collection`** (RFC 6578 WebDAV sync): TTL-based refresh (section 4) is sufficient and simpler. Record per-calendar ETags only if cheap; do not build incremental-sync machinery now. Capability probe (step 5) may note `sync-collection` support for a future phase.
- Cache invalidation = TTL expiry + (optionally) a conditional re-REPORT; on 304-equivalent the cached intervals stand. Keep it boring: `busy_cache.fetched_at` + TTL is the whole design.

---
## 2. Provider Interop Matrix

All rows verified 2026-12-14 against provider docs/issues unless marked "empirical (PITFALLS.md, 2026-11-20)". Bookie implements **zero provider-specific code** — the matrix drives *tests and docs*, not branches.

| Provider | CalDAV endpoint | Auth | `calendar-query` + time-range | `free-busy-query` | Quirks that shape Bookie |
|---|---|---|---|---|---|
| **Nextcloud** | `https://host/remote.php/dav/` (subpath installs: `/nextcloud/remote.php/dav/`) | App password (Basic) | Yes; trailing-slash sensitivity fixed in PR #46079 — but *offer* the slash-normalized escape hatch anyway | Yes (server-dependent) | Requires `Authorization` on **every** request (no 401-challenge retry); PHP proxies can strip the auth header → Basic auth "mysteriously" breaks (PITFALLS.md:244) |
| **Radicale** (3.9.3, PyPI-verified 2026-12-14) | `https://host/` (its own root; `/.well-known/caldav` may 401 before redirect) | htpasswd Basic | **Unreliable** — time-range filter has a history of bugs (whole-day DURATION, VALARM, VTODO fixes in 3.x releases); vdirsyncer docs say time ranges "have no or unpredicted consequences" → client-side filtering mandatory | Partial | `max_expand_occurrence` setting (≥3.7.8) throws HTTP error on large expansion frames → Bookie's occurrence cap must stay below server limits; dev-only interop target (pip install, NOT a runtime dep) |
| **Fastmail** | `https://caldav.fastmail.com/` (auto-discovery) or full calendar URL from Settings → Calendars → Export; **trailing slash significant** (`/dav/` — home-assistant/core#66599; https://www.fastmail.help/hc/en-us/articles/1500000278342, 2026-12-14) | App-specific password (regular password rejected) | Yes | Yes | Good-behaved reference provider; manual-test checklist item |
| **iCloud** | `https://caldav.icloud.com/` | App-specific password | Yes, but **hrefs resolve to a different host** (`pNN-caldav.icloud.com`) → resolve against the answering URL (PITFALLS.md:250) | **400** (empirical, PITFALLS.md:81) | Rate limit ~1 req/sec/account; throttling surfaces as 429 and, since 2026-08, some auth failures as **403 instead of 504** (PITFALLS.md:125) → 403 is *ambiguous* (revoked app password OR throttle); app passwords silently revoked when the Apple ID password changes |
| **Infomaniak kSuite** | `https://sync.infomaniak.com` (https://www.infomaniak.com/en/support/faq/1701/..., 2026-12-14) | Infomaniak ID (uppercase, e.g. `AB12345`) + **application password generated at config.infomaniak.com**; required when 2FA is on | Standard CalDAV — generic client covers it | Untested (assume yes; manual checklist) | **First-class documented provider** (Swiss self-hosting audience): matrix entry + manual test checklist item, zero code (BOOKING-FLOW-REFERENCE.md §3a, re-verified against Infomaniak FAQ 2026-12-14) |
| **Google** | `https://www.google.com/calendar/dav/` (legacy) | **OAuth2/XOAUTH2 only** — basic auth retired (Workspace 2024-09-30, consumer shutdown completed 2025-03-14; PITFALLS.md:104) | n/a for Bookie v1 | Not implemented (their docs: "All reports except free-busy-query are implemented" — PITFALLS.md:81) | **CAL-07 bridge-only**: vdirsyncer (0.21.0, PyPI-verified 2026-12-14) or DavX5 → sync Google into a local password-auth CalDAV server (Radicale/Baïkal/Nextcloud); Bookie connects to the *bridge*, documented up front in README; failure mode without docs = opaque 401 loop (PITFALLS.md:112) |
| **Zoho / Zimbra** (secondary) | provider URLs | Basic | Zoho: hrefs but **empty `calendar-data`** → multiget fallback; Zimbra: plain GET breaks where multiget works (PITFALLS.md:81) | mixed | Covered by the generic fallback chain (multiget), not by code branches |

**Manual test checklist (Phase 2 exit criterion):** Radicale (local, automated-ish), Nextcloud (local or trial), Fastmail (real account), iCloud (real account + app password), Infomaniak (real kSuite account). Google = README documentation check only, no live test.

---

## 3. Crate Pins (live-verified 2026-12-14, drift vs STACK.md 2026-11-20 noted)

Verified via `https://crates.io/api/v1/crates/*` and docs.rs on 2026-12-14. **Drift found:**

### 3.1 Drift corrections (must-fix before planning)

| # | STACK.md claim | Live truth (2026-12-14) | Impact |
|---|---|---|---|
| D1 | reqwest `features = ["rustls-tls"]` (STACK.md:31, :96) | **Feature renamed to `rustls`** in reqwest 0.13.0 ("`rustls-tls` has been renamed to `rustls`" — https://github.com/seanmonstar/reqwest/releases/tag/v0.13.0; crates.io feature map confirms `rustls` exists, `rustls-tls` does not) | Build fails with unknown feature if copied verbatim. Correct pin: `reqwest = { version = "0.13.5", default-features = false, features = ["rustls", "http2"] }` — or simply keep defaults, since **0.13 made rustls the default backend** (`default-tls = ['rustls']`) |
| D2 | "rustls-capable" framing | rustls crypto provider defaults to **aws-lc-rs**, not ring (reqwest 0.13.0 release notes). `rustls-no-provider` exists to choose another | aws-lc-rs needs a C toolchain (cmake/perl) — fine on dev boxes, but **musl cross-builds (DEPLOY-01) must budget for it**; if it bites, `features = ["rustls-no-provider"]` + explicit ring-based rustls is the escape hatch. Record as a phase risk, not a blocker |
| D3 | (implied) `ipaddr` crate for SSRF | **`ipaddr` on crates.io is a dead placeholder**: max version `0.0.0`, all 3 versions **yanked**, last publish 2018-06-25, 4,550 downloads (crates.io API 2026-12-14). The real-world crate people mean is `ipaddress` (mabels, 0.2.13, 237k downloads) — but see §6: neither is needed | Do not `cargo add ipaddr`. Use std + a hand-rolled CIDR table, or `ipnetwork` 0.21.1 (121M downloads, **zero required runtime deps** — its GitHub manifest lists only optional serde/schemars; verified 2026-12-14) |
| D4 | (nothing claimed) std IP classification | **Insufficient on rustc 1.99.1** — compiled probe on this box (2026-12-14): `IpAddr::is_private()` doesn't exist (only `Ipv4Addr::is_private()`); `is_link_local`/`is_global` are **unstable** (feature `ip`, issue #27709); stable `Ipv4Addr::is_private()` returns **false for 169.254/16 and 100.64/10** (not RFC1918); `Ipv6Addr::is_unique_local()` works (fc00::/7 ✓) but **v4-mapped `::ffff:127.0.0.1` reports `is_loopback() == false`** | The SSRF guard needs an explicit blocklist (RFC1918 + loopback + link-local + CGNAT + ULA + v4-mapped IPv6 unwrap), not std predicates alone |

### 3.2 Verified pins (no drift)

| Crate | Pin | Latest (2026-12-14) | Notes for Phase 2 |
|---|---|---|---|
| `reqwest` | 0.13.5 | 0.13.5 (2026-09-08) | Custom methods: `Method::from_bytes(b"PROPFIND")` + `Client::request(method, url)` — confirmed in docs.rs 0.13 API and in the wild (reqwest_dav 0.4 uses exactly this for REPORT/PROPFIND). SSRF hooks: `ClientBuilder::resolve`/`resolve_to_addrs` (pin resolved IPs) and `dns_resolver` exist in 0.13.5. 0.13.5 added `Error::is_dns()` — useful for step-level error classification |
| `quick-xml` | 0.42.0 | 0.42.0 (2026-08-22) | **0.42 was a breaking "String Ergonomics" release**: events store `Cow<str>` (not `Cow<[u8]>`), `Deref<Target = str>`, `decoder()` removed, `Reader::from_str` validates UTF-8 (release notes #963, https://github.com/tafia/quick-xml/releases/tag/v0.42.0). Current API shape: `Reader::from_str` + `read_event()`/`read_event_into(&mut buf)`; `read_to_end(end: QName) -> Result<Span>` for skipping subtrees. No namespace resolution — match on qualified names manually (`D:response`, `C:calendar-data`). Zero-copy string events simplify DAV XML parsing vs 0.38-era docs |
| `icalendar` | 0.17.17 (+ `chrono-tz` + `recurrence`) | 0.17.17 (2026-10-26) | Feature map verified: `recurrence = ["dep:rrule", "chrono-tz", "dep:thiserror"]`, `chrono-tz = ["dep:chrono-tz"]`, default = `["parser"]`. **Cargo.toml:43 currently has only `chrono-tz` → add `recurrence`.** Parse entry: `icalendar::parser::read_calendar(&str)` → `Calendar` (or `Calendar::from_str`, unfolds line-folded input); `EventLike::get_start()/get_end()/get_recurrence()`; `Event::recurrence_id` accessor exists (0.17.3+ docs). Re-exports `rrule` (0.14) |
| `rrule` (via icalendar) | 0.14 | 0.14.0 (2025-04-20) | `Tz` wraps `chrono_tz::Tz` (same stack, no `time` crate); `RRuleSet::all(limit) → {dates, limited}`; all occurrences in DTSTART's zone. Note: icalendar also has a `strict-dates` feature (unexplored — leave off) |
| `wiremock` | 0.6.5 | 0.6.5 (2025-08-24) | `method()` matcher is `AsRef<str>`-based → `method("PROPFIND")`/`method("REPORT")` work (docs.rs 0.6.5 confirmed); `ResponseTemplate::new(207).set_body(xml)` for multistatus fixtures; `Mock::given(...).mount_as_scoped(&server)` for per-test lifecycle. DAV XML fixtures live in `tests/fixtures/` |
| `ipnetwork` (optional, SSRF) | 0.21.1 | 0.21.1 (2025-01-07) | 121M downloads; GitHub manifest: **no required runtime deps** (serde/schemars optional). Alternative: `ipnet` 2.12.3 (842M downloads) or `cidr` 0.3.2. Recommendation: **std-only hand-rolled table** (§6) — the blocklist is ~10 CIDRs; a dep buys little |
| Radicale (dev-only) | 3.9.3 | 3.9.3 (PyPI, 2026-12-14) | `pip install radicale` for manual interop; never a runtime dep |
| vdirsyncer (doc-only) | 0.21.0 | 0.21.0 (PyPI, 2026-12-14) | Google bridge tooling — documentation reference only |

**Licenses:** crates.io API returned no license field for these crates in this session (API quirk); all are known MIT/Apache-2.0 (reqwest, quick-xml MIT, icalendar MIT, rrule MIT, wiremock MIT/Apache-2.0, ipnetwork MIT). Verify with `cargo-deny` at implementation time per the MIT-only constraint — not re-verified live here (flagged, not assumed).

---

## 4. Caching & Fail-Closed Design (CAL-03, D-13, BOOK-06)

### 4.1 Schema is ready; one gap

`migrations/0004_calendar.sql` provides `calendar_connections` (base_url, username, password_bytes BLOB, discovered_home, enabled, last_sync_at, last_error), `calendars` (connection_id FK, url, display_name, check_busy), `busy_cache` (calendar_id FK, range_start, range_end, fetched_at, intervals_json).

**Gap:** `busy_cache` has **no UNIQUE/PK on (calendar_id, range_start, range_end)** — the planner must decide between (a) a new migration adding a unique index + `INSERT ... ON CONFLICT DO UPDATE` upsert, or (b) delete-then-insert per refresh inside one transaction. Option (a) is cleaner and avoids cache-row accumulation; migration numbering continues at 0005. Also decide whether `intervals_json` stores merged UTC interval pairs (`[[start_iso, end_iso], ...]`) — it should, since the engine consumes `Interval` (UTC) directly.

### 4.2 Refresh flow (Pattern 3, ARCHITECTURE.md:165-169 + D-13)

```
page render (slot list for day-window W = today..today+13, UTC bounds)
  → for each enabled connection with check_busy=1 calendars:
      cache hit?  (busy_cache row covering W, fetched_at within TTL)
        → yes: use cached intervals
        → no/stale: REPORT (free-busy fast-path if capability flag set,
                    else calendar-query + client-side expansion)
          → success: upsert busy_cache, intervals usable
          → failure: mark connection unreachable (last_error), keep
                     stale rows ONLY if a "stale-serve" policy allows
  → merge intervals across calendars → engine.compute_slots()
```

- **TTL default:** 5 minutes (PITFALLS.md:131 recommends 5–15 min for page-view caching; ARCHITECTURE's 60–120 s is too aggressive against iCloud's ~1 req/s when a day-strip spans 14 days × N calendars). Config-tunable, default 300 s. The 60 s htmx self-heal poll (UI-SPEC) then hits the cache, not the provider — polling never multiplies provider load.
- **Single-flight/dedup:** N concurrent pageviews must not fire N REPORTs per calendar. Use a per-(connection, window) `tokio::sync::OnceCell`-style in-flight map or a mutex-guarded refresh task; waiters share the result. SQLite row lock is *not* sufficient (a refresh is a network call).
- **Stale-serve policy:** D-13 says fail-closed = "unreachable AND cache TTL expired ⇒ zero slots". This implies a second, longer **stale window** (e.g. serve stale intervals up to TTL + 30 min, clearly labelled) is a *policy choice* — the conservative reading of D-13 is: expired ⇒ no slots, no stale-serve. Recommend the conservative default (expired ⇒ unreachable state), with the stale window as a planner decision (Open Question #3).
- **Rate limiting:** per-connection minimum interval between provider requests (≥1 s for iCloud; a global 1–2 s floor is safe for all). On 429/503 honor `Retry-After`; else exponential backoff **with jitter**; cap consecutive retries; persist backoff state so a restart doesn't re-ramp instantly (PITFALLS.md:132-133). 403 from iCloud is ambiguous (throttle vs revoked password) → after N backoffs, surface `last_error` for the dashboard instead of hammering (PITFALLS.md:135).
- **Phase 3 boundary:** the claim-time live re-check inside the booking transaction (ARCHITECTURE.md:199) is **Phase 3**, not Phase 2 — Phase 2's fail-closed is render-path only.

### 4.3 What the provider layer must expose for BOOK-06 (the trait change)

Current: `async fn busy_intervals(&self, from, to) -> Vec<Interval>` (src/calendar/mod.rs:35) — **no error channel**, so the render path cannot distinguish "healthy & free" from "unreachable". Proposed shape (planner to finalize):

```rust
pub struct BusyRead {
    pub intervals: Vec<Interval>,      // merged UTC busy across calendars
    pub health: CalendarHealth,        // Healthy | Unreachable { detail } | Partial { failed: usize }
}
pub enum ProviderError { /* per-step: Auth, NotFound, Forbidden, Timeout, Parse, RateLimited */ }
async fn busy_read(&self, from, to) -> Result<BusyRead, ProviderError>;
```

Mapping to the three UI-SPEC states:
1. **Calendar unreachable** ← `Err`/`Unreachable` **and** no fresh cache → banner, zero slots, `role="status"`, ~60 s htmx re-fetch (UI-SPEC §1).
2. **Fully booked** ← `Ok` with empty result but engine dropped every candidate on busy overlap → neutral empty state (UI-SPEC §2).
3. **Rules-exclude** ← `Ok`, day has zero candidate windows (overrides/hours/min-notice/window) → neutral empty state with reason (UI-SPEC §3). Distinguish 2 vs 3 by *why* the engine returned empty: candidate generation (windows) empty ⇒ rules-exclude; candidates existed but all overlap busy ⇒ fully booked. The engine already separates these concerns (`windows_for_day` vs busy-overlap filter, src/availability/engine.rs:71-96) — the render path just needs both counts/reasons, no engine reshape.

Invariant locked by tests (UI-SPEC): unreachable state renders **exactly zero** slots; a reachable-but-busy day never shows the unreachable banner.

**NoopProvider** stays as the test fake; the real `CaldavProvider` replaces it in the boot sequence (src/main.rs:98 wires `NoopProvider` into `AppState` today).

---

## 5. SSRF Guard (SEC-02) & Secrets (SEC-04, D-11)

### 5.1 SSRF: what to block, where, and the rebinding question

**Blocklist (default-deny), applied to the resolved IP(s) of every CalDAV URL host:**
- IPv4: `0.0.0.0/8`, `10.0.0.0/8`, `127.0.0.0/8`, `169.254.0.0/16` (link-local + cloud metadata), `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10` (CGNAT), `192.0.0.0/24`, `192.0.2.0/24`, `198.18.0.0/15`, `198.51.100.0/24`, `203.0.113.0/24`, `224.0.0.0/4` (multicast), `240.0.0.0/4` (reserved), `255.255.255.255`.
- IPv6: `::1/128`, `fc00::/7` (ULA), `fe80::/10` (link-local), `::/128` (unspecified), `2001:db8::/32` (documentation), `ff00::/8` (multicast).
- **v4-mapped IPv6 must be unwrapped and re-checked as v4** (`::ffff:10.0.0.1` → block) — std's `is_loopback()` returns false for mapped addresses (compiled probe, 2026-12-14, §3.1 D4).

**Why not std predicates alone:** verified on rustc 1.99.1 (§3.1 D4) — `is_private()` is RFC1918-only and misses link-local/CGNAT; `is_link_local`/`is_global` are unstable; mapped-IPv6 bypasses. A ~40-line hand-rolled CIDR matcher over `std::net::{IpAddr, Ipv4Addr, Ipv6Addr}` keeps the dep tree at zero (project constraint: few crates). `ipnetwork` 0.21.1 (zero required runtime deps) is the acceptable alternative if the planner prefers a tested CIDR library.

**Where it sits — two enforcement points, both needed:**
1. **Config validation (boot):** parse each `[[caldav]].url`, resolve host → if the resolved IP is in a blocked range and the opt-in flag is off → reject the connection at boot with a clear error (fail-fast, before any request). This catches the obvious misconfiguration.
2. **Request time (per HTTP call):** resolve-then-pin. reqwest 0.13.5 exposes `ClientBuilder::resolve`/`resolve_to_addrs` (pin a specific IP) and `dns_resolver` (custom resolver). The guard resolves the host, checks **every** returned IP against the blocklist, then connects to a vetted IP (pinned) — closing the **DNS-rebinding** window where a first lookup returns a public IP and the second (actual connect) returns a private one. Check-then-connect *without* pinning leaves a TOCTOU gap; resolve-then-pin closes it at the cost of one extra resolution per request (cache the pin briefly).

**Opt-in flag for LAN calendars:** a per-connection `allow_private = true` (or a global `[caldav] allow_private_networks`) that skips the blocklist for that connection — the explicit escape hatch SEC-02 requires. Default off. Parameter name/layout is a planner decision (02-CONTEXT leaves it to discretion).

**Scope note:** the guard applies to **admin-supplied CalDAV URLs only** (the trust boundary). Visitor-facing routes are already rate-limited (SEC-03, Phase 1) and don't take URLs.

### 5.2 Secrets (SEC-04 + D-11 interim posture)

- **`SecretString` already guarantees never-logged** (src/secrets.rs:29-39 — `Debug`/`Display` both render `***`; test at :52-58 proves it). `CaldavSection.password` is already a `SecretString` (src/config.rs:192). The tracing layer needs no change — the newtype is the guarantee. **Guard:** ensure no code path calls `.expose()` into a log/format/error string; the only legitimate uses are (a) building the Basic-auth header at request time, (b) seeding `password_bytes` at boot.
- **D-11 interim seeding:** at boot, upsert each `[[caldav]]` config entry into `calendar_connections`; `password_bytes` stores the `SecretString` bytes **unencrypted** (interim posture per REQUIREMENTS V2-07 + 02-CONTEXT D-11). The migration-0004 comment's "Phase 2 crypto layer" is forward-compat wording, **not** a Phase 2 commitment — real encrypted-at-rest is V2-07. `Store::connect` (src/db/mod.rs:41-64) creates the DB with `mode=rwc` but **does not set 0600 perms** — SEC-04 requires `0600` on the DB file; the planner must add a `std::fs::set_permissions` (or `OpenOptions::mode`) step after creation, and document that WAL mode creates `-wal`/`-shm` siblings (also needs 0600, or accept they inherit — decide and note).
- **Opaque BLOB column:** `password_bytes BLOB` (migration-0004:11) is the right home; read it back only at request time to build Basic auth; never select it into a logged struct.
- **DB file perms 0600** is a SEC-04 acceptance criterion — currently unimplemented (gap above).

---

## 6. Google Bridge & Infomaniak (CAL-07, provider matrix entries)

### 6.1 Google — DOCUMENT, don't implement

- **Facts (re-verified):** Google retired basic-auth CalDAV — Workspace 2024-09-30, consumer "less secure apps" shutdown completed **2025-03-14** (PITFALLS.md:104). Password auth against `caldav.googleapis.com` now requires OAuth2/XOAUTH2. Bookie v1 has **no XOAUTH2** (CAL-07, locked decision; native support deferred to V2-05).
- **What Bookie must DOCUMENT (README, up front):**
  1. Google Calendar is supported **only via a bridge**: run **vdirsyncer** (0.21.0, PyPI-verified 2026-12-14) or **DavX5** (Android) to sync Google Calendar into a self-hosted, password-auth CalDAV server (Radicale, Baïkal, or Nextcloud), then point Bookie at *that* server like any other CalDAV account.
  2. The bridge is the user's responsibility; Bookie ships no Google-specific code and stores no Google tokens.
  3. Failure mode if undocumented: "works with Fastmail, 401 with Google" — Google's auth failure is an **opaque 401 loop** (PITFALLS.md:112), so the connect-time test (CAL-01 step-level results) must surface a provider-hint message ("Google requires OAuth2 — use a bridge; see README").
- **What Bookie must NOT implement:** XOAUTH2, Google token storage/refresh, any `caldav.googleapis.com` special-casing. The bridge presents as a generic password-auth CalDAV server → zero code paths.

### 6.2 Infomaniak — first-class documented provider (zero code)

- **Facts (re-verified 2026-12-14 against Infomaniak support FAQ #1701/#1544/#2047):** kSuite CalDAV at **`https://sync.infomaniak.com`**; credentials = Infomaniak username (ID, **uppercase**, e.g. `AB12345`) + **application password generated at `config.infomaniak.com`** (required when 2FA is enabled; otherwise the account password works). Standard CalDAV — the generic client handles it with no provider-specific code (BOOKING-FLOW-REFERENCE.md §3a, confirmed).
- **Action:** add Infomaniak to the **provider interop matrix** (§2) and the **manual test checklist** (Phase 2 exit criterion): connect a real kSuite account, run the discovery chain, confirm busy reads + fail-closed 503/unreachable semantics (BOOKING-FLOW-REFERENCE.md §5).

---

## 7. Test Strategy

### 7.1 wiremock fixtures for the PROPFIND/REPORT chains (automated, primary)

`wiremock` 0.6.5 (verified): `Mock::given(method("PROPFIND")).and(path(...))` + `ResponseTemplate::new(207).set_body(fixture_xml)`. Store recorded/hand-built DAV XML in `tests/fixtures/`:
- **Discovery chain fixtures:** well-known 301 → principal PROPFIND (207 `current-user-principal`) → home PROPFIND (207 `calendar-home-set`, **href on a different host** to exercise iCloud-style resolution) → calendar-list PROPFIND Depth 1 (207 with `resourcetype`/`supported-calendar-component-set`, including a non-VEVENT collection that must be filtered out).
- **Step-failure fixtures (CAL-01):** 401 at principal, 403 at home, 404 at well-known, 411, timeout (wiremock can delay) → assert each maps to the right `ProviderError` variant and the CLI reports the failing step.
- **Busy-read fixtures (CAL-02):** calendar-query 207 with `calendar-data` VEVENTs (single, recurring+RRULE, recurring+EXDATE, RECURRENCE-ID override, TRANSP:TRANSPARENT, all-day DATE-form, VTIMEZONE-bearing); **empty-`calendar-data` → multiget fallback** (Zoho shape); **free-busy-query 400 → calendar-query fallback** (iCloud shape); free-busy-query 200 VFREEBUSY (fast path).
- **Fail-closed fixtures (CAL-03/BOOK-06):** provider 5xx/timeout with **expired cache** → zero slots + unreachable state; with **fresh cache** → cached intervals served; 429/Retry-After → backoff.
- **SSRF fixtures:** URL resolving to 127.0.0.1 / 10.x / 169.254.169.254 / v4-mapped → blocked by default; `allow_private = true` → allowed. (Unit-test the CIDR matcher directly too.)

### 7.2 Local Radicale for manual interop (dev-only, NOT a runtime dep)

`pip install radicale` (3.9.3) → point Bookie at `http://localhost:5232/` (or behind a reverse proxy to exercise the redirect/trailing-slash traps). Manual checklist: connect → discovery → busy read with a recurring event → kill Radicale → confirm unreachable state + zero slots. Radicale's time-range filter is historically buggy → this is exactly the client-side-filtering stress test. Document in the phase's manual-test notes; never add Radicale to Cargo.toml.

### 7.3 RRULE expansion unit tests (the highest-value fixture investment — PITFALLS.md:191)

Pure-function tests on the expansion module (no network): the **exact Cal.com #30195 shape** — weekly *Tuesday* event, query a *Monday* range (must yield **no** phantom busy) and a *Tuesday* range (must yield the occurrence); EXDATE removing the queried occurrence (DATE vs DATE-TIME vs UTC forms); RECURRENCE-ID override moving an occurrence out of a slot; occurrence cap (pathological `FREQ=SECONDLY;COUNT=100000` → capped, `limited` handled); unknown TZID → fail-closed.

### 7.4 DST edge cases (busy UTC instants vs local wall-clock grid)

Phase 1's engine computes slots in **host-zone wall-clock** and excludes DST-gap/ambiguous times (D-07/D-08, src/availability/engine.rs:82-86); busy intervals are **UTC instants**. The intersection must be tested across transitions:
- **EU spring-forward** (e.g. Europe/Paris 2027-03-28): a busy interval anchored 02:30 local on a recurring daily event — the gap hour must not produce a phantom slot or drop a real one.
- **EU fall-back** (ambiguous 02:30 ×2): busy comparison in UTC must still exclude the right instant.
- **Half-hour/45-min offset zone** (Asia/Kolkata / Australia/Eucla): busy UTC instants vs the local grid — no off-by-30-min errors.
- **US transitions** (America/New_York) for a second hemisphere.
Assert: `compute_slots` with injected busy intervals returns the same open slots whether the busy was expressed as UTC instants or derived from local recurring events expanded through the provider layer (the two paths must agree).

### 7.5 Trait/seam tests

`NoopProvider` remains the engine test fake; add a `FakeProvider` returning canned `BusyRead` (healthy/unreachable/partial) to test the three BOOK-06 render states without network. Engine stays pure (no I/O imports — ARCHITECTURE.md:123 invariant).

---

## 8. Open Questions for the Planner

1. **Provider trait shape.** Confirm the `busy_intervals → Result<BusyRead, ProviderError>` (or equivalent) change so the render path can distinguish unreachable vs healthy-vs-busy vs rules-exclude (BOOK-06). The current `Vec<Interval>` return (src/calendar/mod.rs:35) cannot express fail-closed state. This is the single most load-bearing decision in the phase.
2. **`busy_cache` uniqueness.** Add migration 0005 with `UNIQUE(calendar_id, range_start, range_end)` + upsert, or delete-then-insert per refresh? (0004 has no uniqueness — §4.1.) Also: store merged UTC interval pairs in `intervals_json`?
3. **Stale-serve policy.** D-13's conservative reading (expired ⇒ zero slots, no stale) vs a bounded stale window (serve up to TTL + N min, labelled). Recommend conservative default; planner confirms and picks N if a window is kept.
4. **TTL default + rate-limit floor.** Recommend 300 s TTL, ≥1 s per-connection request floor, global backoff-with-jitter on 429/503. Confirm against iCloud's ~1 req/s and the 60 s htmx poll (poll must hit cache, never the provider).
5. **Fail-closed on parse/TZID errors.** Unknown TZID or unparseable RRULE → treat as covering the whole window (fail-closed) vs skip-and-log? Recommend fail-closed (a missing event is time that looks free — PITFALLS.md:89). Confirm the occurrence cap value (e.g. 400–1000) and `limited` handling.
6. **All-day event zone.** `DTSTART;VALUE=DATE` events: block the full day in the **host zone** or the **event's/UTC zone**? Affects DST-edge correctness (§7.4). Recommend host-zone full-day.
7. **SSRF opt-in flag name/layout.** Per-connection `allow_private` vs global `[caldav] allow_private_networks`. Also confirm resolve-then-pin (reqwest `resolve`/`dns_resolver`) as the rebinding defense vs check-then-connect (TOCTOU gap).
8. **DB file 0600.** `Store::connect` doesn't set perms (src/db/mod.rs:41-64). Add `set_permissions(0600)` post-create; decide whether `-wal`/`-shm` siblings also get 0600 or are documented as inheriting. SEC-04 acceptance criterion.
9. **free-busy-query capability caching.** Persist the per-connection "supports free-busy" flag in `calendar_connections` (survives restart) vs in-memory only (re-probe each boot)? Recommend persist.
10. **aws-lc-rs / musl build risk (DEPLOY-01 preview).** reqwest 0.13 defaults rustls crypto to aws-lc-rs (needs cmake/C toolchain). Confirm the phase-2 build works on the musl targets now, or defer the static-build proof to Phase 7 with a noted risk. (`rustls-no-provider` + ring is the escape hatch.)

---

## 9. Corrections to Research-Doc Claims (drift found this session)

Recorded per the "do not silently paper over" rule; each contradicts a 02-CONTEXT.md decision or a `.planning/research/` claim:

| # | Source claim (file:line) | Correction (verified 2026-12-14) |
|---|---|---|
| C1 | STACK.md:31 & :96 — reqwest `features = ["rustls-tls"]` | Feature **renamed to `rustls`** in reqwest 0.13.0; `rustls-tls` no longer exists. Correct pin: `default-features = false, features = ["rustls", "http2"]` (or defaults — rustls is now the default backend). https://github.com/seanmonstar/reqwest/releases/tag/v0.13.0 |
| C2 | STACK.md (implicit) — rustls uses ring | reqwest 0.13 defaults rustls crypto to **aws-lc-rs** (C toolchain/cmake needed; musl-build risk). `rustls-no-provider` is the alternative-provider escape hatch. Same release notes as C1 |
| C3 | Task/context framing — `ipaddr` crate for SSRF | `ipaddr` on crates.io is a **dead placeholder** (max `0.0.0`, all versions yanked, 2018). Use std + hand-rolled CIDR table, or `ipnetwork` 0.21.1 (zero required runtime deps). crates.io API 2026-12-14 |
| C4 | Implicit — std IP predicates suffice for SSRF | **False on rustc 1.99.1** (compiled probe): `IpAddr::is_private()` absent; `is_link_local`/`is_global` unstable; `Ipv4Addr::is_private()` misses 169.254/16 & 100.64/10; v4-mapped `::ffff:127.0.0.1` → `is_loopback() == false`. Explicit blocklist required |
| C5 | 02-CONTEXT.md:137 — "Phase 2 replaces the stub with a real CalDAV impl **behind the same trait**" | The **same trait signature cannot express BOOK-06 fail-closed state** (`Vec<Interval>` has no error/health channel). The trait must change (§4.3). Not a silent gap — a required deviation from "same trait" |
| C6 | Cargo.toml:43 — `icalendar` features `["chrono-tz"]` | Phase 2 needs the **`recurrence`** feature added (pulls `rrule` 0.14) for client-side RRULE expansion (CAL-02). Currently absent |
| C7 | migrations/0004_calendar.sql — `busy_cache` "schema-ready since Phase 1" | **No uniqueness** on (calendar_id, range_start, range_end) → upsert/accumulation problem; needs migration 0005 or delete-then-insert (§4.1) |
| C8 | src/db/mod.rs:41-64 — DB open "ready" for SEC-04 | **No 0600 perms set** on the DB file; SEC-04 requires it. Gap to close in Phase 2 (§5.2) |
| C9 | PITFALLS.md numbering vs 02-CONTEXT.md:121 | 02-CONTEXT cites "Pitfall 6 (recurrence expansion)" but PITFALLS.md:173 numbers recurrence-expansion as **Pitfall 8**; Pitfall 6 (PITFALLS.md:122) is rate-limiting. Minor citation drift — the substance (both pitfalls) is correct and addressed |

No claim was found to *disprove* a locked 02-CONTEXT decision (D-10..D-14 all stand). C5–C9 are implementation-readiness corrections, not decision reversals.

---

*End of Phase 2 research. All version claims verified live 2026-12-14 via crates.io API, docs.rs, RFC editor, provider FAQs, and local compilation probes (rustc 1.99.1).*
