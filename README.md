<div align="center">

# 📅 Bookie

**The self-hosted, CalDAV-native Calendly alternative.**

One binary. Your calendar. Your server. No SaaS, no external services.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.94%2B-orange.svg)
![Status: early development](https://img.shields.io/badge/status-early%20development-yellow.svg)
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

> **v0.1.0 — early development.** Phase 1 (the end-to-end walking skeleton:
> config → self-migrating SQLite → public booking page → a real persisted
> booking, calendar-blind) is complete and verified. CalDAV availability
> lands in Phase 2. **No prebuilt binaries yet** — build from source for now;
> static musl binaries and a container image are planned for Phase 7.

## Features

| Feature | Status |
|---------|--------|
| Public booking page — day strip, grouped slot grid, visitor-timezone detection | ✅ |
| Event types (slug, duration, description, video link) | ✅ |
| Video link presets — Jitsi / kMeet (zero-API) / custom URL template / none (no API-created meetings) | ✅ |
| Weekly availability + DST-safe time engine (gap/ambiguous policies, tested) | ✅ |
| .ics download on the confirmation page | ✅ |
| Per-IP rate limiting on public routes | ✅ |
| SQLite in WAL mode, self-migrating at startup | ✅ |
| Real availability from CalDAV — busy-time read, fail-closed | 🚧 Phase 2 |
| Per-event rules — buffers, minimum notice, booking window, custom hours | 🚧 Phase 2 |
| Date overrides (blocked days / special hours) | 🚧 Phase 2 |
| Race-proof booking — double-booking impossible under concurrency | 📋 Phase 3 |
| Tokenized reschedule & cancel links | 📋 Phase 3 |
| Emails — confirmation, cancellation, reminders via durable SMTP outbox | 📋 Phase 4 |
| Calendar write-back — bookings appear on the host's CalDAV calendar | 📋 Phase 5 |
| Host dashboard — event types, availability, calendars, templates, bookings | 📋 Phase 6 |
| Prebuilt static binaries (x86_64 + aarch64 musl) + `FROM scratch` container | 📋 Phase 7 |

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

> CalDAV connectivity lands in **Phase 2** — today's booking page is
> calendar-blind (availability comes from your configured weekly hours).

## Roadmap

| Phase | Scope |
|-------|-------|
| 1 ✅ | Walking skeleton — end-to-end booking, DST-safe time model, rate limiting |
| 2 🚧 | Real availability — CalDAV busy read + rules engine, fail-closed |
| 3 📋 | Race-proof booking + tokenized self-service (reschedule/cancel) |
| 4 📋 | Email & durable outbox — confirmations, reminders, idempotent sends |
| 5 📋 | Calendar write-back saga — ETag discipline, retries, reconciliation |
| 6 📋 | Host dashboard & admin auth — single-admin login, CRUD, troubleshooter |
| 7 📋 | Packaging & deploy proof — musl static binaries, `FROM scratch` container, systemd |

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

## License

[MIT](LICENSE) © 2026 Cedric Lejeune

---

<sub>Bookie is an independent project — not affiliated with Calendly,
Infomaniak, or any calendar provider. Built with ☕ and Rust.</sub>