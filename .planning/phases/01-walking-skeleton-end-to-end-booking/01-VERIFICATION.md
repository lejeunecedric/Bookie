---
phase: 01-walking-skeleton-end-to-end-booking
status: passed
score: 5/5 success criteria, 8/8 REQ-IDs
created: 2026-11-22
---

# Phase 1: Walking Skeleton — End-to-End Booking — Verification Report

**Phase Goal:** A visitor opens a public slot page and books a real slot that is persisted end-to-end (calendar-blind), on a binary that boots anywhere with TOML/env config and a self-migrating SQLite WAL database.
**Verified:** 2026-11-22 (verifier ran everything below independently at HEAD `61d95a5`)
**Status:** PASSED

## Success Criteria — Goal-Backward Verdicts

### Criterion 1 — Binary boots on clean dir, TOML/env config, self-migrates SQLite WAL, full v1 schema ✓ VERIFIED

Independent proof (verifier-run, not SUMMARY claims):
- Spawned `./target/debug/bookie serve --config /tmp/bookie-verify/config.toml` on a fresh temp dir with `BOOKIE__HOST__TIMEZONE=Europe/Paris` env override — server logged `bookie serving addr=127.0.0.1:38911 version="0.1.0"` and served pages. Env override took effect (page rendered `Showing times in Europe/Paris`).
- `python3 sqlite3` on the freshly created DB: `PRAGMA journal_mode` → **wal**; 9 v1 tables + `_sqlx_migrations` (4 migrations applied): `event_types, availability_rules, date_overrides, bookings, email_outbox, booking_tokens, calendar_connections, calendars, busy_cache`.
- `ux_bookings_slot` present in live DB exactly as promised: `CREATE UNIQUE INDEX ux_bookings_slot ON bookings (event_type_id, local_start) WHERE status IN ('pending','confirmed')` (migrations/0002_bookings.sql:34).
- Outbox/token tables exist with status/attempts/next_retry_at and hashed-token columns (migrations/0003_outbox_tokens.sql).
- Tests: `full_boot_acceptance` (spawns the real binary via `CARGO_BIN_EXE_bookie`, books over raw HTTP/1.1, SIGTERM exit 0), `migrations_create_all_tables`, `wal_on_live_db` — all pass in verifier's `cargo test` run.
- `bookie --version` → `bookie 0.1.0`; `bookie hash-password --password test1234` → `$argon2id$v=19$m=19456,t=2,p=1$...` PHC string (D-02).

### Criterion 2 — `/h/{host}/{event}` shows host-zone slots in visitor tz with visible manual override ✓ VERIFIED

- Live curl: default page → `Showing times in Europe/Paris — change`; `?tz=America/New_York` → `set-cookie: ***` (1 year, SameSite=Lax, **no HttpOnly** — deliberate, inline `Intl` script needs it, why-comment at `src/http/public.rs:44,285`) and `Showing times in America/New_York — change`.
- Inline `Intl.DateTimeFormat().resolvedOptions().timeZone` auto-detect + one-shot re-request present in `templates/slot.html:75`; native `<select>` tz popover (53 curated zones + detected zone).
- Tests: `cross_zone_booking_stores_host_wall_clock` (NY visitor sees 03:00 for the 09:00 Paris slot), `visitor_day_boundaries`, `tz_cookie_set_on_query`, `slot_page_tz_selector_contract`, `slot_page_day_strip_contract`, `visitor_zone_validation_falls_back_to_host` — all pass.

### Criterion 3 — Booking persists name/email/notes/optional attendees; event types + weekly hours seeded via config ✓ VERIFIED

- Live curl POST `/h/host/30min/book` → `303 See Other → /h/host/30min/book/1`; DB row read back via python3: `local_start=2026-11-23T09:00:00, zone_id=Europe/Paris, attendee_name='Verify Agent', attendee_email=verify@example.com, attendees_json=["extra1@example.com","extra2@example.com"], notes='verifier probe', video_url=https://meet.jit.si/bookie-30min-719705, status=confirmed`.
- Config seeding: `boot_open` seeds `[[event_types]]` + `[availability]` weekly hours from TOML (idempotent seeders in `src/db/models.rs`); proven by `end_to_end_booking` (boots from a TOML file) and the live boot above (event `30min` bookable with zero manual DB setup).
- Tests: `end_to_end_booking`, `confirmation_video_attendees_ics_and_foreign_404`, `double_book_returns_409` (count stays 1), `no_js_plain_form_post_completes_booking` — all pass.

### Criterion 4 — Local wall-clock + zone_id storage (UTC derived); DST EU/US/Kolkata locked ✓ VERIFIED

- Schema comment + code enforce source-of-truth direction (migrations/0002_bookings.sql:3-6: `local_start`/`zone_id` are truth, `utc_*` derived at insert, "never the reverse"). Live proof: my booked row stored `09:00 Europe/Paris` with derived `utc_start=08:00` — correct CET offset, computed forward from wall-clock.
- D-07 policy documented at `src/availability/tz.rs:1-3` ("D-07 wall-clock → UTC conversion policy (PITFALLS 1 + 2)… locked by tests/time_model.rs").
- `tests/time_model.rs` (10/10 pass in verifier run): `dst_gap_eu_excluded`, `dst_ambiguous_eu_keeps_first`, `dst_gap_us_excluded`, `dst_ambiguous_us_keeps_first`, `kolkata_halfhour_roundtrip`, `non_dst_zones_full_days`, `day_boundaries_use_host_zone`, `date_overrides_blocked_and_custom`, `day_part_grouping_boundaries`, `visitor_zone_validation_falls_back_to_host`.
- `.ics` live check: `DTSTART;TZID=Europe/Paris:20261123T090000` (never `Z`) with a hand-rolled `BEGIN:VTIMEZONE` block carrying correct 2025 EU transition dates.

### Criterion 5 — Public routes rate-limited, 429 before the booking path ✓ VERIFIED

- Live burst against the running binary (production default 30/60): 19×200 then 16×429 (≈30 total window budget incl. my earlier requests), `retry-after: 18`, Page 4 copy `Slow down a little` served.
- Tests (5/5 pass): `burst_of_six_gets_gets_429_with_retry_after`, **`post_book_path_is_limited_before_handler`** (asserts `COUNT(*)` unchanged — rejection strictly before the booking path), `xff_spoof_without_trusted_proxy_still_trips`, `trusted_proxy_xff_rotation_mints_fresh_buckets`, `xff_ignored_when_socket_outside_trusted_cidr`; plus 7 middleware unit tests (window roll, prune, sha256-hex key, XFF rules).
- Limiter is the outermost `from_fn_with_state` layer on the single public Router (`src/http/mod.rs`); `main.rs:115` uses `into_make_service_with_connect_info::<SocketAddr>()` so production clients get per-client buckets. Log line carries only method/path/status/hex-key — no raw IP.

## Mandatory Gates (verifier-run)

| Gate | Claim | Verifier result |
|---|---|---|
| `cargo test` | 80 pass | **80 passed / 0 failed / 0 ignored** — 44 lib + 0 bin + 5 rate_limit + 10 time_model + 10 ui_contract + 11 walking_skeleton + 0 doc |
| `cargo clippy --all-targets -- -D warnings` | clean | **exit 0** (`Finished dev profile`, zero warnings) |
| HEAD | 61d95a5 | confirmed `61d95a5 docs(01-04): complete plan — tracking`, clean tree |

## Requirements Coverage (8 REQ-IDs)

| REQ | Verdict | Evidence (test / artifact) |
|---|---|---|
| AVAIL-01 event types (slug/title/duration/video) | ✓ SATISFIED | `event_types` table w/ video_mode CHECK + rule columns; config seeding; `end_to_end_booking`, `confirmation_video_attendees_ics_and_foreign_404`, video unit tests (jitsi/custom/none) |
| AVAIL-03 global weekly hours + timezone | ✓ SATISFIED | `[availability]` seeded to `availability_rules`; `weekday_grid_bounds` (31 slots 09:00–16:30), `date_overrides_blocked_and_custom`, live boot seeds Mon–Fri 09:00–17:00 |
| BOOK-01 slot page + tz auto-detect + override | ✓ SATISFIED | Criterion 2 evidence (live curl + 6 tests) |
| BOOK-02 name/email/notes/attendees booking | ✓ SATISFIED | Criterion 3 evidence (live POST → row + `BookForm` validator + `attendees_json` → .ics ATTENDEE lines) |
| SEC-03 public routes rate-limited | ✓ SATISFIED | Criterion 5 evidence (live burst + 5 integration + 7 unit tests) |
| TIME-01 wall-clock + zone_id, UTC derived | ✓ SATISFIED | `cross_zone_booking_stores_host_wall_clock` + migration rule + live row (09:00 Paris → 08:00Z derived) |
| TIME-02 DST gap/ambiguous excluded (EU/US/Kolkata) | ✓ SATISFIED | Full `tests/time_model.rs` DST suite incl. `kolkata_halfhour_roundtrip`; gap-END exclusion documented |
| TIME-03 host-zone compute, visitor-zone display | ✓ SATISFIED | `cross_zone_booking_stores_host_wall_clock`, `visitor_day_boundaries`, `slot_page_tz_selector_contract` |

**Coverage: 8/8.**

## Decisions D-01..D-09 Spot-Check

All honored: D-01 TOML sections incl. inert rule fields + `[smtp]`/`[[caldav]]` accepted-but-unused (config.example.toml + rules.rs doc); D-02 `BOOKIE__SECTION__KEY` (src/config.rs:5, live env override worked) + `serve`/`hash-password`/`--version` + default search `./config.toml` → `/etc/bookie/config.toml` (main.rs:25); D-03 day strip + morning/afternoon/evening groups, askama SSR + vendored htmx 4.0.2, no JS build; D-04 Intl auto-detect + `Showing times in {zone} — change` + cookie persistence; D-05 confirmation page with `.ics` link + "once the host enables email" note (live-verified); D-06 system font stack, `prefers-color-scheme` dark, single configurable accent via inline `:root` block (`accent_css` in templates.rs, WCAG contrast-winner unit tests); D-07 policy comment in tz.rs + locking suite; D-08 visitor-zone day strip, host wall-clock storage; D-09 jitsi `https://meet.jit.si/bookie-{slug}-{n}` (live row), `{code}`/`{slug}` custom templates, none→None.

UI-SPEC copy spot-check: `Slow down a little` (rate_limited.html), `You're booked!` / `Add to calendar (.ics)` / email note (confirmation.html), `That slot was just booked by someone else…` / `No times left` (public.rs consts), `Nothing open on {day}. Try another day.` + `Showing times in {zone} — change` (slot templates) — all verbatim per Copywriting Contract. Page 4 (429) exists with meta refresh = Retry-After.

## Deviations — Verdicts

| Deviation | Verdict |
|---|---|
| sqlx `macros` feature ON (0.9.1 gates `migrate!` behind it) | **ACCEPTED** — Cargo.toml:18-19 documents it; macro-free rule still enforced by negative greps (verifier confirmed no `query!`/`query_as!`/`sqlx.toml` in src) |
| `begin_with("BEGIN IMMEDIATE")` instead of `TransactionOptions` (absent in sqlx 0.9.1) | **ACCEPTED** — rationale comment at service.rs:5-10; arbiter behavior proven by `concurrent_claim_exactly_one_winner` + `double_book_returns_409` |
| Hand-rolled VTIMEZONE (icalendar 0.17 has no builder) | **ACCEPTED** — live .ics carries a correct VTIMEZONE (verified EU transition dates) + `ics_carries_vtimezone_across_dst_boundary` unit test |
| Hand-rolled `config::Cidr` (`std::net::IpNet` unstable) | **ACCEPTED** — plan's own "manual mask, no new dependency" branch; validated at resolve, client_ip tests |
| `ConnectInfo<SocketAddr>` + `into_make_service_with_connect_info` in main | **ACCEPTED** — required for per-client buckets in axum 0.8; live 429 burst confirms it works end-to-end |
| UID `bookie-booking-{int-id}@bookie` (plan said uuid) | **ACCEPTED** — bookings have integer ids in Phase 1; prefix still `bookie-` for Phase 5 reconciliation |
| COMMON_ZONES = 53 (spec said ~40) | **ACCEPTED** — "~40" was a researcher default |

Known-context items (permissive test rate limits, oneshot shared bucket, calendar-blind boundary, hand-rolled VTIMEZONE) confirmed as designed, not gaps.

## Human Verification Recommended (non-blocking)

1. **Visual polish** — open `/h/host/30min` in a real browser (light + dark, mobile + desktop): token spacing, day-strip scroll, tz popover styling, focus rings. Programmatic contract tests pass; aesthetic judgment is human-only.
2. **Real-browser Intl auto-detection** — confirm the one-shot re-request fires once (not in a loop) in a real browser with a non-host timezone; tests cover the server side only.
3. **htmx no-JS degradation feel** — disable JS and click through day strip → form → booking; contract test `no_js_plain_form_post_completes_booking` proves function, not feel.

None block the phase goal.

## Final Verdict

**PASSED — 5/5 success criteria, 8/8 REQ-IDs, 80/80 tests green, clippy clean, all documented deviations accepted.** The verifier independently booted the real binary on a clean directory with env-overridden config, watched it self-migrate a WAL-mode SQLite DB containing the full v1 schema including the `ux_bookings_slot` partial unique index and outbox/token tables, booked a slot end-to-end over raw HTTP (row read back with correct wall-clock + zone_id storage and derived UTC, attendees JSON, jitsi video link), watched the confirmation page and TZID-qualified .ics render, and tripped the rate limiter at the production 30/60 default with the UI-SPEC Page 4 copy. Phase 1 delivers its promise: a walking skeleton that books a real, persisted slot on a binary that boots anywhere. Ready for Phase 2.

---
*Verified: 2026-11-22 · Verifier: Hermes subagent (goal-backward, all evidence independently re-run)*
