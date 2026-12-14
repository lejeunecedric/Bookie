# Stack Research

**Domain:** Self-hosted meeting scheduler (single static binary + SQLite, CalDAV-only calendar integration, SMTP email, public booking page + host dashboard)
**Researched:** 2026-11-20
**Confidence:** HIGH on versions (all verified live against crates.io / docs.rs / GitHub on 2026-11-20); HIGH on language choice; MEDIUM on CalDAV client strategy (hand-rolled vs crate — both viable, trade-offs below)

## Language Decision: Rust

**Recommend Rust. Confidence: HIGH.**

The single-static-binary constraint admits exactly two mainstream answers, Rust and Go. Rust wins here for three concrete reasons:

1. **Owner proven patterns.** The owner already ships Rust services with axum + sqlx + SQLite/WAL (MoriNet, SaussuNet). Reusing muscle memory, error-handling conventions, and deployment scripts beats Go's marginally simpler cross-compile story.
2. **The iCal/CalDAV ecosystem is materially better in Rust.** `icalendar` (0.17.x, actively maintained, RFC 5545 with VTIMEZONE + recurrence) has no Go equivalent of the same quality; Go's best (`github.com/latona-ai/ics`, `arran4/golang-ical`) are thinner and less type-safe.
3. **SQLite static embedding is first-class.** Both `sqlx` and `rusqlite` vendor and statically compile the SQLite C amalgamation (`bundled`), producing one truly dependency-free ELF. Go's `modernc.org/sqlite` is a transpiled port with subtle behavioral gaps; `mattn/go-sqlite3` needs cgo, which kills trivial cross-compilation.

Go remains the right answer only if the owner stops wanting Rust — see Alternatives.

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
| reqwest | 0.13.5 | HTTP client for CalDAV (PROPFIND/REPORT/GET/PUT) | Mature, rustls-capable, supports custom methods (PROPFIND etc.) via `Method::from_bytes`/`Client::request`. Use `default-features = false, features = ["rustls"]` *(corrected 2026-12-14: feature renamed rustls-tls→rustls in v0.13.0 — verified against the 0.13.5 manifest; default crypto provider aws-lc-rs = musl build risk, escape hatch rustls-no-provider+ring)*. [crates.io](https://crates.io/crates/reqwest) — HIGH |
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

**Confidence: MEDIUM-HIGH.** Live findings (2026-11-20):

- **`caldav-rs` — GONE.** 404 on crates.io and docs.rs. Unusable.
- **`dav-client` — GONE.** 404 on crates.io; GitHub repo (`mdvnbh/dav-client`) 404. Unusable.
- **`libdav` 0.11.2** (pimsync project, sourcehut, updated 2026-10-30): real, maintained CalDAV+CardDAV client — the best crate option, but low download count (~59k), sourcehut-hosted, and it hides the request layer you need to control for provider quirks.
- **`fast-dav-rs` 0.19.0** (updated 2026-10-04): active, hyper+rustls, streaming XML — but self-describes as low-level, 0.x with repeated breaking releases (0.4→0.19 churn), and explicitly does not model iCalendar.
- **`dav-xml-client` 0.2.0** (veeso, 2026-09): brand-new minimal WebDAV (4918) client, no CalDAV layer yet.

**Recommendation:** implement a thin CalDAV client (~500–800 LOC) directly on `reqwest` + `quick-xml` + `icalendar`. The protocol surface Bookie needs is small and fixed:

1. DNS well-known / direct URL discovery → `PROPFIND` Depth:1 on principal → calendar-home-set → per-calendar `PROPFIND` (display name, `getctag`, supported-calendar-component-set)
2. `REPORT calendar-query` / `calendar-multiget` for events in a time range (with `expand` for reading existing recurring events)
3. `GET` event → ETag; `PUT` with `If-Match`/`If-None-Match` for conflict-safe booking writes
4. `REPORT free-busy-query` (RFC 4791 §9.9) with GET+expand fallback where unsupported

Provider quirks (iCloud rate limits, Google CalDAV requiring XOAUTH2 bearer tokens as the password, Nextcloud `calendar-proxy` URL shapes) are exactly the layer a generic crate abstracts away — owning the request/response code is a feature, not a cost. Keep the client behind a trait so `libdav`/`fast-dav-rs` can be swapped in if maintenance ever shifts.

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

```bash
# Core (Cargo.toml)
cargo add axum@0.8 tower-http@0.7 tokio@1 --features tokio/full
cargo add sqlx@0.9 --no-default-features --features sqlite,runtime-tokio,chrono,migrate
# CORRECTED 2026-11-20 (plan-phase, verified vs crates.io 0.9.1 manifest):
# `runtime-tokio-rustls` does not exist in sqlx 0.9 — runtime and TLS features were
# split (`runtime-tokio`; TLS is per-database/not applicable to SQLite). Default
# features include `macros` — kept OFF (macro-free convention, no sqlx.toml needed).
cargo add icalendar@0.17 --features chrono-tz,recurrence
cargo add reqwest@0.13 --no-default-features --features rustls,http2   # feature renamed in 0.13 (verified 2026-12-14)
cargo add quick-xml@0.42
cargo add lettre@0.11 --no-default-features --features tokio1-rustls-tls,builder,smtp-transport,pool
cargo add askama@0.16 rust-embed@8 --features rust-embed/axum-ex
cargo add chrono@0.4 chrono-tz@0.10
cargo add tower-sessions@0.15 tower-sessions-sqlx-store@0.16 --features tower-sessions-sqlx-store/sqlite
cargo add argon2@0.6 config@0.15 tracing@0.1 tracing-subscriber@0.3 serde@1 serde_json@1
cargo add url uuid rand secrecy validator clap
cargo add tokio-cron-scheduler@0.15   # optional; interval-loop alternative

# Dev only
cargo add --dev wiremock@0.6 axum-test@22.0.0-rc.1 rstest
```

## Cross-compilation / static-linking story ("runs anywhere")

**Confidence: HIGH** (standard, widely-documented Rust practice).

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

**If Google CalDAV support is required:**
- Google CalDAV accepts only XOAUTH2 bearer tokens (app passwords were retired) — implement an optional OAuth2 token-refresh path (plain reqwest against Google's token endpoint, no SDK) and store the refresh token encrypted-at-rest. Keep it behind the same CalDAV client trait. Confidence: MEDIUM (provider policy changes; re-verify at implementation time).

**If reminders must survive restarts:**
- Persist `reminders_at` on the bookings row in SQLite; the scheduler loop queries due-and-unsent on every tick and after startup. Never keep reminder state only in memory or in a cron-scheduler job list.

**If the Pi is 32-bit:**
- Add `armv7-unknown-linux-musleabihf` target; everything else (rustls, bundled SQLite) is target-agnostic.

**If TLS termination is external (Tailscale/reverse proxy):**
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

---
*Stack research for: self-hosted CalDAV meeting scheduler (single static binary)*
*Researched: 2026-11-20*
