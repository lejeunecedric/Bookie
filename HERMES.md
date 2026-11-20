<!-- GSD:project-start source:PROJECT.md -->
## Project

**Bookie**

Bookie is an open-source Calendly alternative: a self-hosted meeting scheduler where visitors pick an open slot from a public booking page and the booking lands on the host's calendar with confirmation emails and reminders. It is built around **CalDAV** (Google, iCloud, Fastmail, Nextcloud, Radicale — anything that speaks the protocol) and ships as a **single static binary with SQLite**, so it runs on any VPS, Raspberry Pi, or container without external services.

CloudMeet (github.com/dennisklappe/CloudMeet) is the feature reference: event types with per-event rules, availability windows, buffers, email customization. Bookie deliberately does not inherit its Cloudflare-only architecture (Workers, D1, KV) or its Google/Outlook proprietary API integrations.

**Core Value:** A visitor can book a real slot that respects the host's actual calendar (via CalDAV) and availability rules, and the event appears on the host's calendar — deployed by copying one binary to any machine.

### Constraints

- **Tech**: Single static binary, embedded SQLite — no runtime dependencies (no Node, no external DB) — because "run it on anything" is a core requirement, not a nice-to-have.
- **Protocol**: Calendar integration exclusively via CalDAV (RFC 4791 + related) — chosen to cover all major providers with one integration.
- **Dependencies**: Prefer few, well-maintained crates; SMTP for email (no proprietary email APIs).
- **License**: MIT (matching CloudMeet's reference spirit and self-hosting audience).
<!-- GSD:project-end -->

<!-- GSD:stack-start source:research/STACK.md -->
## Technology Stack

## Language Decision: Rust
## Recommended Stack
### Core Technologies
| Technology | Version | Purpose | Why Recommended |
|------------|---------|---------|-----------------|
| Rust | 1.100.0 (stable, 2026-11-12) | Language | MSRV floor set by sqlx 0.9 (needs ≥1.94). [GitHub release](https://github.com/rust-lang/rust/releases) — HIGH |
| tokio | 1.54.1 | Async runtime | De-facto standard; everything below assumes it. [crates.io](https://crates.io/crates/tokio) — HIGH |
| axum | 0.8.9 | HTTP framework (booking page + dashboard + JSON API) | Owner-proven; lightweight tower-based; no heavyweight abstractions. 600M+ downloads. [crates.io](https://crates.io/crates/axum) — HIGH |
| tower-http | 0.7.1 | Middleware: trace, static files, security headers, timeout, CORS | Standard companion to axum. [crates.io](https://crates.io/crates/tower-http) — HIGH |
| sqlx | 0.9.1 | SQLite driver + query builder + migrations | Owner-proven pattern. **0.9 is a real breaking release** (2026-05-06, 0.9.1 on 2026-11-18): new `sqlx.toml` config, `SqlSafeStr` query args, `Migrate` trait changes, repo moved to `transact-rs`. Greenfield project should adopt 0.9 directly. Bundles SQLite statically by default. [CHANGELOG](https://docs.rs/crate/sqlx/latest/source/CHANGELOG.md) — HIGH |
| icalendar | 0.17.17 (2026-10-26) | Parse/serialize VCALENDAR/VEVENT/VTIMEZONE | The maintained RFC 5545 crate; `chrono-tz` feature for VTIMEZONE→IANA mapping, `recurrence` feature pulls `rrule` (useful even if v1 books single events — reading existing recurring events from the host calendar still needs RRULE expansion). [crates.io](https://crates.io/crates/icalendar) — HIGH |
| reqwest | 0.13.5 | HTTP client for CalDAV (PROPFIND/REPORT/GET/PUT) | Mature, rustls-capable, supports custom methods (PROPFIND etc.) via `Method::from_bytes`/`Client::request`. Use `default-features = false, features = ["rustls-tls"]`. [crates.io](https://crates.io/crates/reqwest) — HIGH |
| quick-xml | 0.42.0 | Parse/serialize CalDAV XML (PROPFIND/REPORT bodies) | Fast, streaming-capable; hand-rolling the small DAV XML surface is easier with this than fighting a 0.x DAV crate. [crates.io](https://crates.io/crates/quick-xml) — HIGH |
| lettre | 0.11.24 (2026-11-17) | SMTP client (confirmation/cancel/reminder emails) | The standard Rust mail crate; `tokio1-rustls-tls` feature fits the all-rustls static build; `builder` feature for MIME. [crates.io](https://crates.io/crates/lettre) — HIGH |
| askama | 0.16.1 | Server-rendered HTML templates (booking page + dashboard) | Compile-time templates → zero runtime template deps, fits single-binary goal. 0.16 is current major (macros split into `askama_macros`). [crates.io](https://crates.io/crates/askama) — HIGH |
| rust-embed | 8.14.0 | Embed askama output dir + static assets (CSS, htmx.js) in the binary | `axum-ex` feature gives an axum-ready `RustEmbed` impl. [crates.io](https://crates.io/crates/rust-embed) — HIGH |
| chrono + chrono-tz | 0.4.45 / 0.10.4 | Date/time + full IANA tz database compiled in | Matches `icalendar`'s `chrono-tz` feature (one tz stack, no conversions); tzdb embedded → correct on a Pi with no tzdata package. [crates.io](https://crates.io/crates/chrono-tz) — HIGH |
### Supporting Libraries
| Library | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| tower-sessions | 0.15.0 | Cookie session layer for the admin login | Single-admin dashboard auth; pair with `tower-sessions-sqlx-store` 0.16.0 (`sqlite` feature). [crates.io](https://crates.io/crates/tower-sessions) — HIGH |
| argon2 | 0.6.0 | Password hashing (admin password from config) | Store the **hash** in config, not the plaintext; `password-hash` ecosystem. [crates.io](https://crates.io/crates/argon2) — HIGH |
| tokio-cron-scheduler | 0.15.1 | Reminder scheduling (fire N minutes before event) | Or skip it: a single `tokio::time::interval` tick + SQL query "reminders due" is simpler and crash-safe if state is in SQLite. Either is fine; the interval loop is the leaner default. [crates.io](https://crates.io/crates/tokio-cron-scheduler) — MEDIUM |
| config | 0.15.27 | TOML/env config loading (port, SMTP creds, CalDAV URL, admin hash) | Active; figment is stale (last release 2024-05). [crates.io](https://crates.io/crates/config) — HIGH |
| tracing + tracing-subscriber | 0.1.44 / 0.3.23 | Structured logging | axum/tower-http integrate natively; env-filter for RUST_LOG. — HIGH |
| serde + serde_json | 1.0.229 / 1.0.154 | Config, JSON API, form deserialization | — HIGH |
| url, uuid, rand, anyhow, thiserror, clap | 2.5.8, 1.29.3, 0.10.4, 1.0.104, 2.0.21, 4.6.9 | URL parsing (DAV discovery), booking tokens (uuid v4 in booking URLs), token generation, error plumbing, CLI flags (`serve`, `hash-password`, `migrate`) | Standard glue. rand is now 0.10.x (breaking from 0.8). — HIGH |
| secrecy | 0.10.3 | Wrap SMTP/CalDAV passwords so they never hit `Debug`/logs | — HIGH |
| validator | 0.21.0 | Booking-form validation (email, required fields) | — MEDIUM |
| wiremock | 0.6.5 | Fake CalDAV server in integration tests (scripted PROPFIND/REPORT/GET/PUT responses, ETag flows) | **Essential** — lets you test iCloud/Nextcloud quirks without real servers. httpmock 0.9.0 is the sync-friendly alternative. [crates.io](https://crates.io/crates/wiremock) — HIGH |
| axum-test | 22.0.0-rc.1 | In-process HTTP tests for handlers | Note: currently a release candidate; `tower::ServiceExt::oneshot` is the stable fallback. — MEDIUM |
| htmx | 4.0.2 (vendored JS file, not a crate) | Partial-page interactivity for the dashboard (no JS build) | Vendor `htmx.min.js` into the embedded assets dir. [GitHub release](https://github.com/bigskysoftware/htmx/releases) — HIGH |
### CalDAV client: hand-rolled over reqwest + quick-xml (recommended)
- **`caldav-rs` — GONE.** 404 on crates.io and docs.rs. Unusable.
- **`dav-client` — GONE.** 404 on crates.io; GitHub repo (`mdvnbh/dav-client`) 404. Unusable.
- **`libdav` 0.11.2** (pimsync project, sourcehut, updated 2026-10-30): real, maintained CalDAV+CardDAV client — the best crate option, but low download count (~59k), sourcehut-hosted, and it hides the request layer you need to control for provider quirks.
- **`fast-dav-rs` 0.19.0** (updated 2026-10-04): active, hyper+rustls, streaming XML — but self-describes as low-level, 0.x with repeated breaking releases (0.4→0.19 churn), and explicitly does not model iCalendar.
- **`dav-xml-client` 0.2.0** (veeso, 2026-09): brand-new minimal WebDAV (4918) client, no CalDAV layer yet.
### Development Tools
| Tool | Purpose | Notes |
|------|---------|-------|
| cargo | Build + `sqlx migrate` (via sqlx-cli or built-in `Migrator`) | sqlx 0.9: `cargo install sqlx-cli` (no `--locked` — sqlx no longer tracks Cargo.lock). Prefer embedding migrations with `Migrator::new` so the binary self-migrates at startup — required for the "copy one file, run anywhere" UX. |
| cargo-machete / cargo-udeps | Dead-dependency checks | Keep the dep tree small (project constraint). |
| cargo-deny | License (MIT-only compat) + advisory audit | MIT license goal. |
| musl-tools (`musl-gcc`) + `rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl` | Static Linux builds incl. Pi | See cross-compile section. |
| cargo-zigbuild 0.24.1 | Alternative cross-compile (glibc ARM via zig) | Useful if musl-on-old-Pi is a problem. [crates.io](https://crates.io/crates/cargo-zigbuild) — HIGH |
| wiremock-based test fixtures | Recorded PROPFIND/REPORT XML from real servers (Nextcloud, Radicale, iCloud) | Store fixture XML in `tests/fixtures/`. |
## Installation
# Core (Cargo.toml)
# Dev only
## Cross-compilation / static-linking story ("runs anywhere")
- **x86_64 VPS:** `rustup target add x86_64-unknown-linux-musl` → `cargo build --release --target x86_64-unknown-linux-musl`. Needs `musl-tools` (musl-gcc) because sqlx's bundled SQLite compiles C. All-rustls (no OpenSSL) + musl = one static ELF, runs on any distro/container regardless of glibc version.
- **Raspberry Pi:** `aarch64-unknown-linux-musl` for Pi 2–5 on 64-bit OS (the common case in 2026); same musl-gcc approach, or `cargo zigbuild --target aarch64-unknown-linux-gnu` to avoid musl entirely. 32-bit Pi OS would need `armv7-unknown-linux-musleabihf` — support only if requested.
- **Containers:** `FROM scratch` (or distroless) + the static binary + a volume for `bookie.db`. No CA certs needed if rustls `webpki-roots` is enabled (add it — CalDAV/SMTP TLS then works with zero system files).
- **Avoid:** OpenSSL/native-tls anywhere in the tree (breaks static builds); `cross` is fine but slower and stale as a crate (0.2.5, 2023) — zigbuild is the 2026 default.
## Alternatives Considered
| Recommended | Alternative | When to use alternative |
|-------------|-------------|-------------------------|
| Rust | Go (chi/sqlc/modernc-sqlite) | Only if the owner abandons Rust; loses the icalendar ecosystem and proven in-house patterns |
| sqlx 0.9 | rusqlite 0.43 (+ tokio-rusqlite) | If sqlx 0.9's churn (May 2026 breaking release) bites: rusqlite is older, steadier, `bundled` feature; but loses async + compile-time-checked queries and the owner's existing patterns |
| Hand-rolled CalDAV (reqwest+quick-xml) | libdav 0.11 / fast-dav-rs 0.19 | If protocol coverage grows (sync tokens, scheduling messages, CardDAV) and maintenance cost exceeds control; both are the only live CalDAV crates after caldav-rs/dav-client vanished |
| icalendar 0.17 | ical 0.11 (ical-rs) | Never for new work — `ical` last released 2024-03-13, effectively stale |
| askama + htmx + rust-embed | SvelteKit SPA compiled in via rust-embed | Only if the dashboard grows real-time/complex state; adds a Node build step to every release and a second language — against the project's spirit |
| tower-sessions | axum-extra CookieJar (signed cookies) | If even a session store feels heavy for one admin; stateless signed cookies are defensible for single-user auth |
| config 0.15 | figment 0.10 | figment is nicer API-wise but stale (2024-05) |
| tokio interval loop | tokio-cron-scheduler 0.15 | Use the scheduler only if reminders need wall-clock cron expressions; interval+SQL is crash-safe and one less dep |
| wiremock | httpmock 0.9 | httpmock if you want mock-server assertions; wiremock is the async/axum convention |
## What NOT to Use
| Avoid | Why | Use Instead |
|-------|-----|-------------|
| `caldav-rs`, `dav-client` | **No longer exist on crates.io (404 verified 2026-11-20)** — do not plan around them | Hand-rolled reqwest+quick-xml client (or libdav) |
| `ical` crate | Stale since 2024-03; VTIMEZONE handling inferior | `icalendar` 0.17 with `chrono-tz` |
| Diesel / SeaORM | Full ORM is overkill for ~8 tables; both add heavy deps and fight sqlx-style runtime queries | sqlx queries + `sqlx::migrate!` |
| actix-web / rocket / warp | actix has its own runtime conventions, rocket is maintenance-mode, warp is frozen/abandoned (maintainer stepped away; deprecated in 2024) | axum 0.8 |
| OpenSSL / native-tls (in reqwest, lettre, sqlx) | Breaks static musl builds, drags system libssl | rustls everywhere + `webpki-roots` |
| async-std | Effectively abandoned; ecosystem has consolidated on tokio | tokio 1.54 |
| Cloud SDKs (AWS SES, SendGrid, Google APIs) | Violates "plain SMTP, no proprietary APIs" constraint | lettre SMTP with any provider's SMTP endpoint |
| jsonwebtoken / OAuth flows | Single-admin cookie session doesn't need JWT machinery; OIDC is explicitly deferred | tower-sessions + argon2 |
| `figment` | No release since 2024-05 | config 0.15 |
| axum 0.7, sqlx 0.8, reqwest 0.12, askama 0.14 | Previous majors — all superseded (axum 0.8 since 2025-01, sqlx 0.9 since 2026-05, reqwest 0.13 since 2026, askama 0.16 since 2026); greenfield has no reason to start on them | Current versions above |
| SvelteKit/React build pipeline | Node at build time + asset-sync complexity for a form-driven dashboard | askama + htmx 4 vendored via rust-embed |
## Stack Patterns by Variant
- Google CalDAV accepts only XOAUTH2 bearer tokens (app passwords were retired) — implement an optional OAuth2 token-refresh path (plain reqwest against Google's token endpoint, no SDK) and store the refresh token encrypted-at-rest. Keep it behind the same CalDAV client trait. Confidence: MEDIUM (provider policy changes; re-verify at implementation time).
- Persist `reminders_at` on the bookings row in SQLite; the scheduler loop queries due-and-unsent on every tick and after startup. Never keep reminder state only in memory or in a cron-scheduler job list.
- Add `armv7-unknown-linux-musleabihf` target; everything else (rustls, bundled SQLite) is target-agnostic.
- Ship plain HTTP binding by default (matches the owner's Tailscale VPS setup); optional built-in rustls serving via axum-server later. Don't add axum-server now — one less dep.
## Version Compatibility
| Package A | Compatible With | Notes |
|-----------|-----------------|-------|
| sqlx 0.9.1 | Rust ≥ 1.94 (have 1.100) | Breaking vs 0.8: `SqlSafeStr` query args, `Migrate` trait, `sqlx.toml` (feature `sqlx-toml`, off by default). Owner's 0.8 patterns need a one-time port. |
| sqlx 0.9 + tower-sessions-sqlx-store 0.16 | force `chrono` | sqlx 0.9 changelog explicitly documents forcing chrono when both `time` and `chrono` could be enabled — pick chrono project-wide. |
| axum 0.8.9 | tower 0.5, tower-http 0.7, hyper 1.x | tower-http 0.6 pairs with older stacks; use 0.7. |
| tower-sessions 0.15 | axum 0.8 (via axum-core 0.4) | Use `session_layer()` extractor form. |
| icalendar 0.17 | chrono-tz 0.10 via `chrono-tz` feature | Same tz stack as app code — no `time` crate anywhere. |
| lettre 0.11 | tokio1 + rustls | Feature is `tokio1-rustls-tls`; default `native-tls` must be disabled. |
| askama 0.16 | breaking vs 0.14/0.15 | Config/derive restructure (`askama_macros`); fine for greenfield. |
| reqwest 0.13 | hyper 1.x, rustls | `default-features=false` to drop native-tls. |
| rand 0.10 | breaking vs 0.8 | API changed (`rand::rng()`, distributions moved); most tutorials show 0.8. |
## Sources
- https://crates.io/api/v1/crates/* — live version/date/download checks for all ~50 crates (2026-11-20) — HIGH
- https://docs.rs/crate/sqlx/latest/source/CHANGELOG.md — sqlx 0.9.0 (2026-05-06) breaking changes, MSRV 1.94, repo transfer — HIGH
- https://github.com/rust-lang/rust/releases — Rust 1.100.0 (2026-11-12) — HIGH
- https://github.com/bigskysoftware/htmx/releases — htmx v4.0.2 (2026-11-18) — HIGH
- https://crates.io/crates/caldav-rs, /dav-client, /ical-timezones — all HTTP 404 (removed/never-published) — HIGH
- https://lib.rs/crates/fast-dav-rs, https://crates.io/crates/libdav — live CalDAV crate landscape — HIGH
- https://docs.rs/fast-dav-rs/latest/fast_dav_rs/ — fast-dav-rs non-goals ("does not model iCalendar") — HIGH
- https://crates.io/crates/icalendar (features API) — `chrono-tz` + `recurrence` features — HIGH
- RFC 4791 (CalDAV), RFC 5545 (iCalendar) — protocol surface for the hand-rolled client — HIGH
- Owner context: PROJECT.md (MoriNet axum+sqlx+SQLite proven in-house) — HIGH
<!-- GSD:stack-end -->

<!-- GSD:conventions-start source:CONVENTIONS.md -->
## Conventions

Conventions not yet established. Will populate as patterns emerge during development.
<!-- GSD:conventions-end -->

<!-- GSD:architecture-start source:ARCHITECTURE.md -->
## Architecture

Architecture not yet mapped. Follow existing patterns found in the codebase.
<!-- GSD:architecture-end -->

<!-- GSD:skills-start source:skills/ -->
## Project Skills

No project skills found. Add skills to any of: `.claude/skills/`, `.agents/skills/`, `.cursor/skills/`, `.github/skills/`, or `.codex/skills/` with a `SKILL.md` index file.
<!-- GSD:skills-end -->

<!-- GSD:workflow-start source:GSD defaults -->
## GSD Workflow Enforcement

Before using Edit, Write, or other file-changing tools, start work through a GSD command so planning artifacts and execution context stay in sync.

Use these entry points:
- `/gsd-quick` for small fixes, doc updates, and ad-hoc tasks
- `/gsd-debug` for investigation and bug fixing
- `/gsd-execute-phase` for planned phase work

Do not make direct repo edits outside a GSD workflow unless the user explicitly asks to bypass it.
<!-- GSD:workflow-end -->



<!-- GSD:profile-start -->
## Developer Profile

> Profile not yet configured. Run `/gsd-profile-user` to generate your developer profile.
> This section is managed by `generate-claude-profile` -- do not edit manually.
<!-- GSD:profile-end -->
