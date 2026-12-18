<div align="center">

# 📅 Bookie

**The self-hosted, CalDAV-native Calendly alternative.**

One binary. Your calendar. Your server. No SaaS, no external services.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.94%2B-orange.svg)
![Status: Phase 7 complete](https://img.shields.io/badge/status-Phase%207%20complete-blue.svg)
![Calendar: CalDAV](https://img.shields.io/badge/calendar-CalDAV-green.svg)
![Storage: SQLite](https://img.shields.io/badge/storage-SQLite-lightgrey.svg)

</div>

---

## What is Bookie?

Bookie is an open-source meeting scheduler where visitors pick an open slot
from a public booking page and the booking lands on the host's **real
calendar** — respecting existing events via CalDAV busy-time reads, with
confirmation emails and reminders.

It is built around standard **CalDAV** (RFC 4791), so one integration covers
Nextcloud, Radicale, Fastmail, iCloud and Infomaniak — and Google Calendar
via a documented bridge. It ships as a **single binary with an embedded
SQLite**: copy it to any VPS, Raspberry Pi, or container, and it runs.

## Why Bookie?

- 🦀 **Single static binary** — no Node, no runtime DB, no external services
- 📆 **CalDAV-native** — one open protocol for every major provider, no proprietary APIs
- 🔒 **Self-hosted** — your calendar data never leaves your server
- 🚫 **Fail-closed by design** — if a calendar is unreachable, Bookie offers *zero*
  slots rather than risk a double-booking. A page offering a clashing slot is
  broken on sight.
- 🆓 **MIT licensed**

## Current status

> **Phase 7 complete.** Phases 1–7 and 999.1 are **complete and verified**:
> 
> - ✅ **Phase 1** — Walking skeleton: end-to-end booking, DST-safe time model, rate limiting
> - ✅ **Phase 2** — Real availability: CalDAV busy read + rules engine, fail-closed
> - ✅ **Phase 999.1** — kMeet video preset (zero-API room URLs for Infomaniak hosts)
> - ✅ **Phase 3** — Race-proof booking + tokenized self-service (reschedule/cancel)
> - ✅ **Phase 4** — Email & durable outbox: confirmations, reminders, idempotent sends
> - ✅ **Phase 5** — Calendar write-back saga: ETag discipline, retries, reconciliation
> - ✅ **Phase 6** — Host dashboard & admin auth: CRUD, booking management, troubleshooter
> - ✅ **Phase 7** — Packaging & deploy proof: `/healthz`, systemd unit, deploy docs, webpki-roots TLS wiring, Dockerfile + build script
>
> **Deploy artifacts shipped:** `Dockerfile` (FROM scratch), `deploy/bookie.service`,
> `docs/DEPLOY.md`, `scripts/build-static.sh`. The musl cross-build and `docker build`
> were **not executed** in the Phase 7 environment (no musl-gcc, no docker) — see
> [`docs/DEPLOY.md`](docs/DEPLOY.md) for exact verification status and steps.
>
> **Latest verification** (2026-12-19): `cargo fmt --check` clean,
> `cargo clippy --all-targets -- -D warnings` clean, `cargo test`
> **442 passed / 0 failed / 0 ignored** across 40 test binaries.

## Features

|| Feature | Status |
|---------|--------|
| Public booking page — day strip, grouped slot grid, visitor-timezone detection | ✅ |
| Event types (slug, duration, description, video link) | ✅ |
| Video link presets — Jitsi / kMeet (zero-API) / custom URL template / none | ✅ |
| Weekly availability + DST-safe time engine (gap/ambiguous policies, tested) | ✅ |
| .ics download on the confirmation page | ✅ |
| Per-IP rate limiting on public routes | ✅ |
| SQLite in WAL mode, self-migrating at startup | ✅ |
| Real availability from CalDAV — busy-time read, fail-closed | ✅ |
| Per-event rules — buffers, minimum notice, booking window, custom hours | ✅ |
| Date overrides (blocked days / special hours) | ✅ |
| Race-proof booking — double-booking impossible under concurrency | ✅ |
| Tokenized reschedule & cancel links | ✅ |
| Emails — confirmation, cancellation, reminders via durable SMTP outbox | ✅ |
| Calendar write-back — bookings appear on the host's CalDAV calendar | ✅ |
| Host dashboard — event types, availability, calendars, templates, bookings | ✅ Phase 6 |
| Availability troubleshooter — 6 reason codes, read-only, fail-closed | ✅ Phase 6 |
| `/healthz` — process/DB/calendar health, unauthenticated, not rate-limited | ✅ Phase 7 |
| systemd unit + deploy/backup docs (WAL-on-NFS warning) | ✅ Phase 7 |
| webpki-roots TLS wiring — HTTPS works in FROM scratch, zero system certs | ✅ Phase 7 |
| `Dockerfile` (FROM scratch) + `scripts/build-static.sh` (musl x86_64/aarch64) | ✅ Phase 7 (build not executed — no musl-gcc/docker in env) |

## Project Evolution & Cost Tracking

This project uses **GSD (Get Shit Done)** methodology with **TDD (Test-Driven Development)**.
All phases are documented in [`.planning/`](.planning/) and follow a strict **RED→GREEN→REFACTOR** cycle.

### Phase Completion Summary

| Phase | Plans | Status | Completion Date | Lines Changed | Tokens | Estimated Cost (Halogen) |
|-------|-------|--------|-----------------|---------------|--------|---------------------------|
| 1 | 4/4 | ✅ | 2026-11-22 | ~1,200 | ~4,800 | ~0.048€ |
| 2 | 6/6 | ✅ | 2026-12-16 | ~2,500 | ~10,000 | ~0.100€ |
| 999.1 | 2/2 | ✅ | 2026-12-16 | ~150 | ~600 | ~0.006€ |
| 3 | 3/3 | ✅ | 2026-12-17 | ~800 | ~3,200 | ~0.032€ |
| 4 | 7/7 | ✅ | 2026-12-17 | ~1,800 | ~7,200 | ~0.072€ |
| 5 | 8/8 | ✅ | 2026-12-18 | ~2,100 | ~8,400 | ~0.084€ |
| 6 | 4/4 | ✅ | 2026-12-18 | +1,273 | ~3,280 | ~0.033€ |
| **7** | **1/1** | **✅** | **2026-12-19** | **+1,665 / -67** | **11,769,749** (Vibe, 3 runs) | **Vibe Code +0.30€ · API +0.13€** |
| **Total** | **35/35** | | | **~12,300** | **~37,280 + 11.77M Vibe** | **~0.373€ + 0.43€ Vibe** |

> **Latest commit (a504e38)**: `docs(07): Phase 7 planning docs, ROADMAP/STATE/REQUIREMENTS/README updates`
> **Phase 7 tokens** (Mistral Vibe via `vibe_delegate`, measured `usage` export + budget deltas):
> 3 runs, 11,769,749 tokens total (mostly cached input), `cost_usd: 0.0` reported on subscription,
> **Vibe Code +0.30 €, Allocation API +0.13 €**.
> **Unverified in Phase 7**: musl cross-build (no `musl-gcc` on the build host) and `docker build`
> (no docker). See `.planning/phases/07-packaging-deploy-proof/07-VERIFICATION.md`.

### Development Principles

- **TDD First**: Every feature starts with failing tests (RED), then minimal implementation (GREEN), then cleanup (REFACTOR)
- **Fail-Closed**: Calendar unreachable = zero slots offered (never stale-open)
- **No Secrets in Logs**: All sensitive data (passwords, tokens) stored in opaque columns
- **Static Binary**: Single file deployment with embedded SQLite (WAL mode)
- **CalDAV-Only**: No proprietary calendar APIs (Google requires bridge in v1)

## Google Calendar: bridge-only in v1

**Read this before installing if your calendar is Google.** Google
Calendar is supported **only via a documented bridge**, never natively:
Bookie ships **zero Google-specific code**, **stores no Google tokens**,
and has **no XOAUTH2 in v1** (native Google support is a deferred V2
decision). Google retired password-based CalDAV — OAuth2 is the only
auth it accepts now — so a direct connection fails with an opaque 401
loop.

The bridge: run **[vdirsyncer](https://vdirsyncer.pimux.nl/)** (0.21.x)
or **[DavX5](https://davx5.org/)** (Android) to sync your Google
Calendar into a self-hosted, password-auth CalDAV server you operate —
Radicale, Baïkal, or Nextcloud all work. Then point Bookie at that
server like any other CalDAV account. The bridge is yours to operate;
Bookie never talks to Google.

If you point Bookie at a Google host anyway, `bookie caldav-test`
detects the 401 and prints a hint pointing back to this section — the
bridge instruction is the documented escape.

Full provider endpoints, auth shapes, and quirks (Nextcloud, Radicale,
Fastmail, iCloud, Infomaniak kSuite, Google-bridge):
[`docs/PROVIDERS.md`](docs/PROVIDERS.md). Phase 2 exit-criterion manual
test procedures: [`docs/MANUAL-TEST-CHECKLIST.md`](docs/MANUAL-TEST-CHECKLIST.md).

## Quick start

Requires **Rust 1.94+** (edition 2024).

```bash
git clone https://github.com/lejeunecedric/Bookie.git
cd Bookie
cargo build --release

# configure: copy the example and edit host slug, timezone, event types
cp config.example.toml config.toml

# run — the database is created and migrated automatically on first boot
./target/release/bookie serve --config config.toml
```

Then open `http://localhost:3000/h/<host-slug>/<event-slug>` and book a slot.

### Static binary & Docker

```bash
# Static musl build (requires musl-tools / musl-gcc)
./scripts/build-static.sh          # x86_64 + aarch64

# Docker (FROM scratch, non-root, bundled tzdata)
docker build -t bookie:latest .
docker run -d -p 3000:3000 -v bookie-data:/data bookie:latest
```

### CLI

```text
bookie serve --config <path>   run the booking server
bookie hash-password            print an argon2id hash for the (upcoming) dashboard auth
bookie caldav-test --config <path>
                                walk the CalDAV discovery chain for every [[caldav]]
                                account and print each step's result; exits non-zero
                                if any step fails. On a 401 from a Google host it
                                prints the OAuth2 bridge hint (see above).
bookie --version                print the version
```

### Configuration

TOML file + environment overrides (`BOOKIE__SECTION__KEY`, double underscore):

```toml
[server]
bind_addr = "0.0.0.0:3000"
base_url  = "https://booking.example.com"
db_path   = "bookie.db"            # WAL mode, self-migrating
accent_color = "#2563eb"           # the UI derives light/dark from this one color

[host]
slug         = "your-name"
display_name = "Your Name"
timezone     = "Europe/Paris"      # IANA name, validated at boot

[[event_types]]
slug         = "30min"
title        = "30 Minute Meeting"
duration_min = 30
video        = "jitsi"             # "jitsi" | "custom" | "kmeet" | "none"

[[availability.weekly]]
day   = "monday"
start = "09:00"
end   = "17:00"
# ... plus one-off overrides: [[availability.date_overrides]] (blocked/custom days)
```

See [`config.example.toml`](config.example.toml) for the fully commented
reference — every section is optional, absent keys fall back to defaults.

**kMeet — the zero-API video preset.** For Infomaniak kSuite hosts, set
`video = "kmeet"` on an event type: Bookie builds
`https://{kmeet_host}/bookie-{slug}-{code}` locally at booking time — no
Infomaniak API calls, no room to pre-create. kMeet rooms materialize lazily
on join, so the URL works the moment a visitor opens it. The host is global
config (`[video] kmeet_host`, default `kmeet.infomaniak.com`, env
`BOOKIE__VIDEO__KMEET_HOST`). See
[`docs/PROVIDERS.md`](docs/PROVIDERS.md#infomaniak-ksuite--first-class-zero-code).

## Deployment & Ops

- **`GET /healthz`** — unauthenticated, not rate-limited. Returns JSON with `process`/`db`/`calendar` checks. `200` when healthy, `503` when DB unwritable or calendar unreachable. See [`docs/DEPLOY.md`](docs/DEPLOY.md#6-health-monitoring--healthz-deploy-03) for the full payload contract.
- **systemd** — hardened unit at [`deploy/bookie.service`](deploy/bookie.service)
- **Backup** — SQLite `.backup` or `VACUUM INTO`; **DB on local disk — WAL breaks on NFS**
- **Full guide** — [`docs/DEPLOY.md`](docs/DEPLOY.md): build, install, systemd, Docker, backup/restore, monitoring

## Calendar providers

Bookie speaks standard CalDAV only — no provider-specific code paths:

| Provider | How it connects |
|----------|-----------------|
| Nextcloud | native CalDAV |
| Radicale | native CalDAV |
| Fastmail | native CalDAV (application password) |
| iCloud | native CalDAV (application password) |
| Infomaniak kSuite | native CalDAV (`sync.infomaniak.com`, application passwords) |
| Google Calendar | via bridge (vdirsyncer / DavX5 → any password-auth CalDAV server); native XOAUTH2 deferred to v2 |

Full endpoints, auth shapes, per-provider quirks, and the secrets
posture: [`docs/PROVIDERS.md`](docs/PROVIDERS.md). Phase 2 exit-criterion
manual test procedures: [`docs/MANUAL-TEST-CHECKLIST.md`](docs/MANUAL-TEST-CHECKLIST.md).

## Roadmap

|| Phase | Scope | Status |
|-------|-------|--------|
| 1 | Walking skeleton — end-to-end booking, DST-safe time model, rate limiting | ✅ 2026-11-22 |
| 2 | Real availability — CalDAV busy read + rules engine, fail-closed | ✅ 2026-12-16 |
| 999.1 | kMeet video preset — zero-API room URLs | ✅ 2026-12-16 |
| 3 | Race-proof booking + tokenized self-service (reschedule/cancel) | ✅ 2026-12-17 |
| 4 | Email & durable outbox — confirmations, reminders, idempotent sends | ✅ 2026-12-17 |
| 5 | Calendar write-back saga — ETag discipline, retries, reconciliation | ✅ 2026-12-18 |
| 6 | Host dashboard & admin auth — single-admin login, CRUD, troubleshooter | ✅ 2026-12-18 |
| 7 | Packaging & deploy proof — /healthz, systemd, deploy docs, Dockerfile, webpki-roots TLS | ✅ 2026-12-19* |

\* musl cross-build and docker build not verified in Phase 7 environment (no musl-gcc/docker). See [`docs/DEPLOY.md`](docs/DEPLOY.md).

Full plans, requirements and verification docs live in
[`.planning/`](.planning/) — this project dogfoods its own GSD workflow.
Feature reference: [CloudMeet](https://github.com/dennisklappe/CloudMeet)
(benchmark for features; its Cloudflare-only architecture is the
anti-pattern Bookie escapes).

## Architecture

- **Rust** — axum 0.8 + tower-http, sqlx 0.9 with bundled SQLite (WAL),
  askama + htmx (server-rendered, no JS build step), `icalendar` for
  VEVENT/.ics, hand-rolled CalDAV client (reqwest + quick-xml), lettre for
  SMTP, rustls everywhere → truly static binaries
- **Pure availability engine** — no I/O, injected clock; the CalDAV provider
  sits behind a `CalendarProvider` seam and is fail-closed by contract
- **Full v1 schema on day one** — bookings, outbox, tokens, calendar
  connections; the double-booking arbiter is a partial unique index claimed
  under `BEGIN IMMEDIATE`
- **Ops-friendly** — graceful shutdown (SIGTERM/SIGINT), structured logging
  without PII, secrets in opaque columns that never hit logs

## Development

```bash
cargo test      # full suite — time model, booking flow, rate limiting, schema
cargo clippy    # lints
cargo fmt       # formatting
```

## Contributing

This project follows **GSD methodology** with strict **TDD**:

1. **Fork** the repository
2. **Create a feature branch** (`git checkout -b feat/your-feature`)
3. **Write tests first** (RED phase) — they must fail initially
4. **Implement minimally** (GREEN phase) — make tests pass
5. **Refactor** — clean up while keeping tests green
6. **Update documentation** — including this README if needed
7. **Push and create a PR** — all CI checks must pass

See [`.planning/ROADMAP.md`](.planning/ROADMAP.md) for detailed phase plans.

## License

[MIT](LICENSE) © 2026 Cedric Lejeune

---

<sub>Bookie is an independent project — not affiliated with Calendly,
Infomaniak, or any calendar provider. Built with ☕ and Rust.</sub>
