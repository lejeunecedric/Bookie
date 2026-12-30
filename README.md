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
| **CalDAV-native** | Works with your existing calendar (Nextcloud, Radicale, Fastmail, iCloud, Infomaniak…). |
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
| ✉️ | **Email** | Confirmation with `.ics`, cancellation/reschedule notices and 24 h / 1 h reminders — all through a durable SQLite outbox, never inline in a request; delivery stays pending until the admin SMTP test succeeds. |
| 🧰 | **Admin dashboard** | Single-admin login (argon2, hardened sessions, CSRF), CRUD over event types, availability, calendars and email templates, SMTP settings with a write-only encrypted password and test-before-save, booking list with sync warnings, and a read-only troubleshooter that explains why a slot is withheld. |
| 🌍 | **i18n & branding** | Public and admin interfaces in FR/EN/DE/ES; configurable logo, site name and accent color. |
| 🎥 | **Video links** | Jitsi, Infomaniak kMeet (zero-API room URLs), custom URL or none. |
| 🏥 | **Operations** | `/healthz` (process / DB / calendar), rate limiting on public routes, SSRF guards for CalDAV and pinned SMTP, a dedicated SMTP key credential, one binary with embedded self-migrating SQLite (WAL). |

## Screenshots

**Public booking page** — visitors pick a slot in their own timezone, with host branding and FR/EN/DE/ES language selection:

<img src="docs/screenshots/booking-page.png" alt="Public booking page: event title, day strip with the selected day, morning and afternoon slot grids, language selector" width="420">

**Host dashboard** (`/admin`) — event types, availability, calendars, email templates, branding, bookings and the availability troubleshooter in one workspace:

![Host dashboard: navigation bar and overview of event types, availability, calendars, email templates, bookings and troubleshooter sections](docs/screenshots/admin-dashboard.png)

## Calendar connection

For Nextcloud, Radicale, Fastmail, iCloud, Infomaniak and other CalDAV servers, see the [provider guide](docs/PROVIDERS.md) for endpoints, authentication and compatibility notes.
If you're using Google or Microsoft, you do have self-booking features available, but if you want the polished look of Bookie, you will have to find CalDAV bridges to connect to.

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

Configure `[admin].username` (the `username` key under `[admin]`) or `BOOKIE__ADMIN__USERNAME`, and put the generated hash (not the plaintext password) in `config.toml` as `[admin].password_hash` (or `BOOKIE__ADMIN__PASSWORD_HASH`). Admin login is disabled while the username is blank or absent. Keep the sample host and event type to try the links below, or adjust the host slug, timezone, event types and weekly hours. Set `server.base_url` to the URL visitors will actually use.

```bash
./target/release/bookie serve --config config.toml
```

- **Book a meeting:** [http://localhost:3000/h/host/30min](http://localhost:3000/h/host/30min) with the sample configuration. The URL pattern is `/h/<host-slug>/<event-slug>`.
- **Open the dashboard:** [http://localhost:3000/admin/login](http://localhost:3000/admin/login). Sign in with **both the admin username and the password** you used to generate the hash.
- **Check the instance:** [http://localhost:3000/healthz](http://localhost:3000/healthz). SQLite is created and migrated automatically.

The sample runs without a calendar or SMTP. To connect a real calendar, use the dashboard or populate `[[caldav]]` in the TOML file. For email, open [/admin/smtp](http://localhost:3000/admin/smtp) and use **Test and save**; a self-addressed test must succeed before queued emails are released. `[smtp]` and `BOOKIE__SMTP__*` are legacy one-time import sources only, never runtime fallbacks. The [example configuration](config.example.toml) documents the import contract and other `BOOKIE__SECTION__KEY` overrides; see [SMTP email operations](#smtp-email-operations).

> For deployment, use an HTTPS reverse proxy and set `server.base_url` to the public `https://` URL. Bookie uses that scheme to decide whether to mark admin cookies `Secure`. Use HTTP only for local testing.

## SMTP email operations

### Runtime dashboard and one-time legacy import

The runtime SMTP account is a SQLite singleton managed in `/admin/smtp`. `[smtp]` and `BOOKIE__SMTP__*` are read only as raw input to the tolerant, one-time legacy import in the shared boot sequence; they are **never a runtime fallback**. The `smtp_legacy_imported` anti-reimport marker makes later TOML/env values irrelevant, even when malformed. Admin saves and clears preserve or set this marker, and legacy import never overwrites an existing admin row.

| Legacy source/state at boot | Result |
| --- | --- |
| Absent, empty or all-blank | Marked no-op (`empty` status); no SMTP row is created. |
| Valid and complete | Imported once with `delivery_verified=false`, the marker and `imported_unverified` status; no email or network test is sent. |
| Partial, unknown key, wrong type, invalid or malformed SMTP value | Sanitized `invalid` status, no imported row or success marker; boot and calendar continue, and a corrected source is retried on the next boot. |
| Key needed for password encryption is absent, unreadable or malformed | Sanitized `key_error` status and no success marker; provision a valid key and run `sudo systemctl restart bookie` to retry. |
| Admin row already exists when import is attempted | The row is preserved, marked `existing`, and legacy values are not parsed or imported. |

This is an upgrade migration path, not a way to configure a new account later: an empty first boot also sets the marker. After import, use `/admin/smtp` for every runtime change.

Legacy values are strict once parsing is attempted:

- `host` and `from` are required nonblank strings. `port` is an integer or decimal string from 1 to 65535 and defaults to 587. `allow_private` is a boolean or a case-insensitive `"true"`/`"false"` string and defaults to `false`; unknown keys and other value types are invalid.
- `from` must be one canonical addr-spec, without a display name, angle brackets or comments. The same value is used for SMTP and the calendar `ORGANIZER`.
- `username` and `password` must be supplied together, or both omitted for no-auth. Blank handling is field-specific for empty/whitespace strings: blank `username`/`password` strings are absent (both absent means no-auth; only one present is invalid); blank `host`/`from` strings are missing required fields; blank `port`/`allow_private` strings are invalid in a partial, nonempty configuration. Absent/null `port` and `allow_private` retain their defaults. An entirely blank legacy configuration is a marked no-op before these field checks.
- Tolerance applies to SMTP values so they cannot abort deserialization; syntactically invalid TOML or invalid core configuration can still abort boot.

After successful admin verification (**Test and save**) in the dashboard, remove the legacy plaintext `[smtp]` values and `BOOKIE__SMTP__*` entries and rotate any exposed secrets. This does **not** promise forensic erasure: historical backups, WAL files and checkpoints can retain earlier plaintext and need separate retention/disposal handling.

### Test before replacement, password handling and clears

An import sends nothing. Until **Test and save** succeeds in `/admin/smtp`, email rows remain pending without attempts or retry-timestamp changes; calendar work continues. The admin test is the only direct runtime send: it sends a real message addressed to the candidate `from` address **before** replacing the active account. A failed test leaves the previous account active. A successful test commits `delivery_verified=true` and then activates the exact tested settings/transport snapshot; booking emails still travel through the outbox.

The password is write-only: it is encrypted at rest, never rendered back into the form and never logged. Host, port, FROM and username remain visible. An **empty (zero-length) admin password preserves the existing secret only when the submitted username is nonblank and an old secret exists**; it never implicitly clears authentication. A blank username with an old secret is refused, and a nonblank username without an old secret also requires a password. Use **Remove authentication** (`clear-auth`) to clear credentials explicitly. A non-empty password replaces the secret with the exact submitted bytes. The explicit clear actions are:

- **Remove authentication** (`clear-auth`) deletes both username and password, preserves host/port/FROM/`allow_private`, marks the row unverified and sends nothing. Emails wait for a new successful test.
- **Delete the SMTP configuration** (`clear`) deletes the singleton and sends nothing. Both clears preserve or set the anti-reimport marker and require no old encryption key.

### Dedicated SMTP key, rotation and recovery

SMTP password ciphertext uses the dedicated AAD `bookie-smtp-password-v1`. Its key and AAD are independent of CalDAV; the CalDAV key, blob format and AAD are unchanged. Provision the SMTP key in one of two ways:

- **Direct-file profile:** `BOOKIE_SMTP_KEY_FILE=/etc/bookie/bookie-smtp-key` names an explicit key file and takes precedence over the systemd credential. The file must contain exactly **32 raw bytes** or **64 hexadecimal characters** (surrounding whitespace is tolerated). The direct file is read by the **runtime identity**: use a runtime-owned file with mode **0600**, namely `bookie:bookie` for the supplied unit or `65534:65534` for the `FROM scratch` image. Never make the key world-readable.
- **systemd credential profile:** use `LoadCredential=bookie-smtp-key:/etc/bookie/bookie-smtp-key`. Provision that source as **`root:root 0600`** with the same 32-byte/64-hex format. The supplied [unit example](deploy/bookie.service) keeps this line commented so installations without a key still start. Uncomment it only after provisioning the source; systemd reads it before dropping privileges and exposes it under `$CREDENTIALS_DIRECTORY`.

A valid key is required to create or replace a password ciphertext, including a password-bearing legacy import. No-auth writes and both clear actions do not require a key. On an existing encrypted row, a missing or wrong key produces a sanitized admin error: **boot and calendar continue, while emails remain pending**. Restore the correct key and run `sudo systemctl restart bookie` to reload the row, or enter a **nonblank replacement password** under a new valid key and use **Test and save**. Empty-password preservation with a nonblank username needs to decrypt the old secret and therefore cannot recover from a wrong key; removing authentication or deleting the configuration remains available without the old key.

### STARTTLS, deadline and network policy

STARTTLS with rustls is required; the default port is **587**. Implicit TLS on port 465 and plaintext SMTP are not supported, and production uses public certificate roots. A 30-second default deadline covers DNS, connect, STARTTLS, authentication, DATA and the final response. Blocking DNS runs inside that deadline; a detached resolver may finish later, but expiry permits no subsequent pin, connection or send.

SMTP `allow_private` defaults to **`false`** (default-deny). Every resolved address is checked after IPv4-mapped IPv6 normalization, and the connection is pinned to a validated address without a second resolution. See the [Deployment and operations guide, §8](docs/DEPLOY.md#8-smtp-operation-and-migration-phase-8) for the exact opt-in LAN ranges, always-forbidden ranges, outbox quotas and crash-recovery details.

## Documentation

| Guide | What it covers |
| --- | --- |
| [Deployment and operations](docs/DEPLOY.md) | Release binary, static builds, systemd, Docker, HTTPS, SQLite backups, health checks, SMTP key/network policy, outbox quotas and recovery |
| [Calendar providers](docs/PROVIDERS.md) | CalDAV endpoints, credentials, Google bridge and provider-specific notes |
| [Manual verification checklist](docs/MANUAL-TEST-CHECKLIST.md) | Live CalDAV interoperability, conditional SMTP staging and dashboard smoke checks |
| [Example configuration](config.example.toml) | Server, host, booking rules, calendar, legacy SMTP import and admin settings |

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
