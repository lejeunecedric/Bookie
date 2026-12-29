<p align="center">
  <img src="docs/logo.svg" alt="Bookie — calendar brand mark" width="96">
</p>

# Bookie

**A self-hosted scheduling tool for CalDAV calendars.** Share a booking link, let visitors choose a free time, and have Bookie write the meeting to your calendar.

[![MIT license](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE) [Releases](https://github.com/lejeunecedric/Bookie/releases) · [Deployment guide](docs/DEPLOY.md) · [Calendar providers](docs/PROVIDERS.md)

Bookie runs as one Rust executable with embedded SQLite and web assets. There is no separate database or frontend build. Connect a CalDAV account for calendar sync and an SMTP server for email delivery.

## Why Bookie

| | |
|---|---|
| **Self-hosted** | One Rust binary with embedded SQLite. No database server, no frontend build, no cloud account. |
| **CalDAV-native** | Works with your existing calendar (Nextcloud, Radicale, Fastmail, iCloud, Infomaniak…). Google Calendar via a documented bridge. |
| **Honest availability** | Slots come from your real calendar and your rules. If safe availability cannot be established, Bookie hides slots rather than guessing. |
| **Private by design** | Credentials encrypted at rest, secrets never logged, tokenized self-service links, no third-party APIs. |

## Features

| | Feature | What it does |
|---|---|---|
| 📅 | **Booking page** | Visitors see open slots in their own timezone (auto-detected, with manual override), pick a time and get a confirmation with `.ics`. |
| 🔁 | **Self-service** | Reschedule and cancellation through secure, expiring, single-use token links — no visitor account needed. |
| 🛡️ | **Race-proof booking** | Double-booking is impossible: a database partial unique index inside the claim transaction arbitrates concurrent claims. |
| 🗓 | **Real availability** | Weekly hours (per-day checkboxes in the dashboard), « unavailable » date-range blocks, per-event rules (buffers, minimum notice, booking horizon) and live CalDAV busy time. Fail-closed: an unreachable calendar yields zero bookable slots. |
| 🔗 | **Calendar write-back** | Confirmed bookings are written to your CalDAV calendar; reschedule/cancel update them in place (ETag discipline). Failed writes retry via the outbox and stay visible in the dashboard. |
| ✉️ | **Email** | Confirmation with `.ics`, cancellation/reschedule notices and 24 h / 1 h reminders — all through a durable SQLite outbox, never inline in a request. |
| 🧰 | **Admin dashboard** | Single-admin login (argon2, hardened sessions, CSRF), CRUD over event types, availability, calendars and email templates, booking list with sync warnings, and a read-only troubleshooter that explains why a slot is withheld. |
| 🌍 | **i18n & branding** | Public and admin interfaces in FR/EN/DE/ES; configurable logo, site name and accent color. |
| 🎥 | **Video links** | Jitsi, Infomaniak kMeet (zero-API room URLs), custom URL or none. |
| 🏥 | **Operations** | `/healthz` (process / DB / calendar), rate limiting on public routes, SSRF guard on CalDAV URLs, one binary with embedded self-migrating SQLite (WAL). |

## Screenshots

**Public booking page** — visitors pick a slot in their own timezone, with host branding and FR/EN/DE/ES language selection:

<img src="docs/screenshots/booking-page.png" alt="Public booking page: event title, day strip with the selected day, morning and afternoon slot grids, language selector" width="420">

**Host dashboard** (`/admin`) — event types, availability, calendars, email templates, branding, bookings and the availability troubleshooter in one workspace:

![Host dashboard: navigation bar and overview of event types, availability, calendars, email templates, bookings and troubleshooter sections](docs/screenshots/admin-dashboard.png)

## Google Calendar: bridge-only

Bookie has zero Google-specific code for calendar integration, stores no Google tokens and has no XOAUTH2 in v1. Use [vdirsyncer](https://vdirsyncer.pimux.nl/) or [DavX5](https://davx5.org/) to sync Google Calendar into a password-authenticated CalDAV server you control, then connect Bookie to that server. Bookie does not connect to Google directly. If a Google host returns a `401`, `bookie caldav-test` prints a bridge hint.

For Nextcloud, Radicale, Fastmail, iCloud, Infomaniak and other CalDAV servers, see the [provider guide](docs/PROVIDERS.md) for endpoints, authentication and compatibility notes.

## Quick start

### 1. Get the executable

The [v0.2.0 release](https://github.com/lejeunecedric/Bookie/releases/tag/v0.2.0) provides a dynamically linked Linux x86-64 binary with the redesigned admin dashboard, public interface localization (FR/EN/DE/ES), branding, and encrypted-at-rest CalDAV credentials. Building from source needs Rust 1.94 or newer and a C toolchain for bundled SQLite.

```bash
git clone https://github.com/lejeunecedric/Bookie.git
cd Bookie
cargo build --locked --release
```

### 2. Configure and run Bookie

```bash
cp config.example.toml config.toml
./target/release/bookie hash-password
```

Put the generated hash (not the plaintext password) in `config.toml` as `[admin]` → `password_hash`. Keep the sample host and event type to try the links below, or adjust the host slug, timezone, event types and weekly hours. Set `server.base_url` to the URL visitors will actually use.

```bash
./target/release/bookie serve --config config.toml
```

- **Book a meeting:** [http://localhost:3000/h/host/30min](http://localhost:3000/h/host/30min) with the sample configuration. The URL pattern is `/h/<host-slug>/<event-slug>`.
- **Open the dashboard:** [http://localhost:3000/admin/login](http://localhost:3000/admin/login). Sign in with the password you used to generate the hash.
- **Check the instance:** [http://localhost:3000/healthz](http://localhost:3000/healthz). SQLite is created and migrated automatically.

The sample runs without a calendar or SMTP. To connect a real calendar, use the dashboard or populate `[[caldav]]` in the TOML file. Use `[smtp]` for email. The [example configuration](config.example.toml) documents the settings and `BOOKIE__SECTION__KEY` environment overrides.

> For deployment, use an HTTPS reverse proxy and set `server.base_url` to the public `https://` URL. Bookie uses that scheme to decide whether to mark admin cookies `Secure`. Use HTTP only for local testing.

## Documentation

| Guide | What it covers |
| --- | --- |
| [Deployment and operations](docs/DEPLOY.md) | Release binary, static builds, systemd, Docker, HTTPS, SQLite backups and health checks |
| [Calendar providers](docs/PROVIDERS.md) | CalDAV endpoints, credentials, Google bridge and provider-specific notes |
| [Manual verification checklist](docs/MANUAL-TEST-CHECKLIST.md) | Live CalDAV interoperability and dashboard smoke checks |
| [Example configuration](config.example.toml) | Server, host, booking rules, calendar, email and admin settings |

Useful commands: `bookie --version`, `bookie serve --config <path>`, `bookie hash-password`, and `bookie caldav-test --config <path>`. The last command reports CalDAV discovery steps for accounts in the loaded config.

Static musl and Docker build recipes are included. They are separate from the published GNU/Linux binary and were not verified in the packaging test environment. Keep the SQLite database on local storage, not NFS.

## Development

```bash
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The app uses axum, SQLx with bundled SQLite, and server-rendered Askama templates. Project plans and verification notes live in [`.planning/`](.planning/PROJECT.md); see the [roadmap](.planning/ROADMAP.md) for development history. Contributions are welcome: include tests for behavior changes and update the relevant docs.

## License

[MIT](LICENSE). Bookie is independent of Calendly and calendar providers.
