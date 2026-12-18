---
id: 07-01
phase: 07-packaging-deploy-proof
wave: 1
type: tdd
status: complete
---

# 07-01 Summary: Packaging & Deploy Proof (DEPLOY-01..04)

## Objective
Prove the "copy one file, run anywhere" claim as an acceptance gate: static musl build script, FROM scratch Dockerfile, honest `/healthz` endpoint, systemd unit + deploy/backup docs, and webpki-roots TLS wiring for zero-system-cert HTTPS.

## Requirements Addressed
- **DEPLOY-01**: Static musl build script + webpki-roots TLS wiring (build NOT executed — no musl-gcc)
- **DEPLOY-02**: FROM scratch Dockerfile (docker build NOT executed — no docker)
- **DEPLOY-03**: `/healthz` endpoint — ✅ fully implemented and tested (9 tests)
- **DEPLOY-04**: systemd unit + deploy/backup docs with WAL/NFS warning — ✅ shipped

## Implementation

### DEPLOY-03: /healthz endpoint (TDD RED → GREEN)

**Files created/modified:**
- `src/http/healthz.rs` — handler with three checks (process, db, calendar)
- `src/http/mod.rs` — `/healthz` merged OUTSIDE the rate limiter, unauthenticated
- `tests/healthz.rs` — 9 acceptance tests

**Design decisions (D-69..D-72):**
- Unauthenticated: infrastructure probes carry no credentials
- Outside SEC-03 rate limiter: load balancers must never be throttled
- DB check is read-only: `BEGIN IMMEDIATE` / `ROLLBACK` on a single acquired connection — proves writability without mutating any row
- Calendar check: calls injected `CalendarProvider::busy_read` over now→now+1h with 5s timeout; maps `CalendarHealth` → reachable/degraded/unreachable/not_configured
- Status: 200 when DB writable AND calendar OK; 503 otherwise

**JSON payload:**
```json
{
  "status": "ok | degraded | failing",
  "checks": {
    "process": "up",
    "db": "writable | unreachable",
    "calendar": "reachable | degraded | unreachable | not_configured"
  }
}
```

**Test coverage (9 tests, all passing):**
1. `healthz_returns_200_with_all_checks_passing` — NoopProvider → 200, calendar=not_configured
2. `healthz_returns_200_when_calendar_reachable` — FakeProvider::healthy() → 200, calendar=reachable
3. `healthz_returns_503_when_calendar_unreachable` — FakeProvider::unreachable() → 503
4. `healthz_returns_503_when_db_unwritable` — closed pool → 503, db=unreachable
5. `healthz_is_unauthenticated` — no cookies/auth needed, never 401/redirect
6. `healthz_is_not_rate_limited` — 10 requests at rpm=2, never 429; public page IS limited (sanity)
7. `healthz_does_not_mutate_bookings` — book slot, hammer /healthz, booking count unchanged
8. `healthz_json_shape_is_stable` — exact field names asserted
9. `healthz_returns_200_when_calendar_degraded` — Partial health → 200, calendar=degraded

### DEPLOY-01: webpki-roots TLS wiring (D-67) — ✅ compiles cleanly

**Files created/modified:**
- `src/tls.rs` — `webpki_root_store_client_config()` builds a `rustls::ClientConfig` backed by `webpki_roots::TLS_SERVER_ROOTS` with the aws-lc-rs provider
- `Cargo.toml` — added `rustls = { version = "0.23", features = ["aws-lc-rs"] }`
- `src/lib.rs` — registered `pub mod tls;`
- `src/calendar/ssrf.rs` — `pinned_client_with_timeouts` now uses `.use_preconfigured_tls(...)` 

**Key learning:** `use_preconfigured_tls` downcasts to `Option<rustls::ClientConfig>` via `Any`. Passing `Some(config)` creates `Option<Option<ClientConfig>>` which fails the downcast ("Unknown TLS backend"). Passing `config` directly (letting reqwest wrap it in `Some` internally) works.

**Result:** HTTPS CalDAV now works with zero system cert files — required for FROM scratch containers. All 442 tests pass.

**Caveat:** LAN calendars with internal/self-signed CAs are not in the Mozilla root program. Documented in docs/DEPLOY.md.

### DEPLOY-01: musl build script — ⚠️ NOT verified (no musl-gcc)

**File created:** `scripts/build-static.sh` — reproducible build for x86_64 + aarch64 musl targets.

**What was attempted:**
- `rustup target add x86_64-unknown-linux-musl` → ✅ succeeded
- `rustup target add aarch64-unknown-linux-musl` → ✅ succeeded
- `cargo build --release --target x86_64-unknown-linux-musl` → ❌ Failed: `failed to find tool "x86_64-linux-musl-gcc": No such file or directory` (cc-rs, needed by ring/aws-lc-sys/libsqlite3-sys)
- `cargo build --release --target aarch64-unknown-linux-musl` → ❌ Failed: `failed to find tool "aarch64-linux-musl-gcc"` (ring v0.17.14 build script)
- `apt-get install -y musl-tools` → ❌ Failed: `Could not open lock file /var/lib/dpkg/lock-frontend - open (13: Permission denied)` (no root)

**Honest status:** The build script is provided and correct. The musl cross-build was NOT verified in this environment. Run `./scripts/build-static.sh` on a host with `musl-tools` installed.

### DEPLOY-02: Dockerfile — ⚠️ NOT verified (no docker)

**File created:** `Dockerfile` — multi-stage (rust:1-slim-bookworm builder + FROM scratch final).

**Static review:**
- Builder installs musl-tools, adds x86_64-unknown-linux-musl target, builds release, strips binary
- Final stage: `FROM scratch`, copies binary + `/usr/share/zoneinfo`, `USER 65534:65534`, `VOLUME /data`, `EXPOSE 3000`, env defaults for bind_addr and db_path
- Healthcheck commented out (no shell in scratch) — external probe documented

**What was attempted:**
- `command -v docker` → absent (exit 1)

**Honest status:** `docker build` and `docker run` were NOT executed. Run on a docker-enabled host to verify.

### DEPLOY-04: systemd unit + deploy docs — ✅ shipped

**Files created:**
- `deploy/bookie.service` — hardened unit: `User=bookie`, `ProtectSystem=strict`, `ReadWritePaths=/var/lib/bookie`, `NoNewPrivileges=true`, `Restart=on-failure`, `EnvironmentFile=-/etc/bookie/bookie.env`
- `docs/DEPLOY.md` — comprehensive guide: build, config, systemd install, Docker, backup/restore (online `.backup` + offline copy), **explicit "DB on local disk — WAL breaks on NFS" warning**, /healthz semantics, verification checklist

## Files Created/Modified Summary

| File | Change |
|------|--------|
| `src/http/healthz.rs` | NEW — /healthz handler |
| `src/http/mod.rs` | MODIFIED — /healthz merged outside rate limiter |
| `src/tls.rs` | NEW — webpki-roots ClientConfig builder |
| `src/lib.rs` | MODIFIED — registered `pub mod tls;` |
| `src/calendar/ssrf.rs` | MODIFIED — use_preconfigured_tls in pinned_client |
| `Cargo.toml` | MODIFIED — added rustls dep |
| `Cargo.lock` | MODIFIED — rustls dependency tree |
| `tests/healthz.rs` | NEW — 9 acceptance tests |
| `scripts/build-static.sh` | NEW — musl build script |
| `Dockerfile` | NEW — FROM scratch multi-stage |
| `deploy/bookie.service` | NEW — systemd unit |
| `docs/DEPLOY.md` | NEW — deploy/backup guide |
| `README.md` | MODIFIED — status, features, healthz section |

## Verification Gates
- ✅ `cargo fmt --check` — clean
- ✅ `cargo clippy --all-targets -- -D warnings` — clean
- ✅ `cargo test` — 442 passed, 0 failed (9 new healthz + 2 new tls tests)

## Unverified Items (honest report)

| Item | Status | Reason |
|------|--------|--------|
| musl x86_64 build | NOT verified | `x86_64-linux-musl-gcc` not found; no root to install musl-tools |
| musl aarch64 build | NOT verified | `aarch64-linux-musl-gcc` not found; same reason |
| docker build | NOT verified | `docker` binary absent from environment |
| docker run | NOT verified | same |
