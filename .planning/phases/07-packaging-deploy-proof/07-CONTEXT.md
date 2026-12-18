# Phase 7: Packaging & Deploy Proof - Context

**Gathered:** 2026-12-19
**Status:** Ready for planning
**Source:** ROADMAP.md + REQUIREMENTS.md + repository inspection; autonomous yolo defaults applied

<domain>
## Phase Boundary

Prove the "copy one file, run anywhere" claim as an acceptance gate: static musl binaries (x86_64 + aarch64) with embedded SQLite that self-migrate at startup, a `FROM scratch` container image with bundled tzdata, an honest `/healthz` endpoint distinguishing process-up / DB-writable / calendar-reachable, and deploy/backup documentation (systemd unit + the "DB on local disk — WAL breaks on NFS" warning). This phase adds no new product features — it packages and proves what Phases 1–6 built.

</domain>

<decisions>
## Implementation Decisions

### DEPLOY-01 — Static musl binaries
- **D-66:** Build script `scripts/build-static.sh` targets `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` via `rustup target add` + `cargo build --release --target <triple>`. The script is reproducible and idempotent. If a target cannot be installed or built in the current environment, the script and docs state precisely what was verified and what was not — no unverified claims.
- **D-67:** rustls trusted-root wiring using the already-declared `webpki-roots` crate is attempted only if it compiles cleanly. The Cargo.toml notes document that reqwest 0.13's `rustls` feature hardcodes `rustls-platform-verifier` and that webpki-roots 0.26's legacy TrustAnchor type does not convert cleanly into `reqwest::Certificate`. If clean wiring proves impossible without changing the reqwest feature set, the deviation is documented rather than forcing a broken build.

### DEPLOY-02 — FROM scratch container
- **D-68:** Multi-stage `Dockerfile`: a builder stage (rust + musl target) produces the static binary; the final `FROM scratch` stage copies only the binary and bundled tzdata, runs as non-root (numeric UID), exposes the configured port, and documents the volume for `bookie.db`. Docker may be unavailable in the build environment — static verification (file exists, syntax sanity) is performed and any unexecuted `docker build`/`docker run` is explicitly listed as unverified.

### DEPLOY-03 — /healthz endpoint
- **D-69:** `GET /healthz` is **unauthenticated** (infrastructure probes carry no credentials) and sits **outside** the SEC-03 rate limiter (load balancers and k8s probes must never be rate-limited). It returns JSON distinguishing three checks: `process` (always "up" when responding), `db` ("writable" / "unreachable"), and `calendar` ("reachable" / "unreachable" / "not_configured" / "degraded").
- **D-70:** Status codes: **200** when all applicable checks pass (calendar `not_configured` is acceptable for calendar-less installs); **503** when DB is not writable or a configured calendar is unreachable. The JSON body always reports every check individually.
- **D-71:** The DB-writable check is **read-only** — it acquires and releases a write lock (`BEGIN IMMEDIATE` / `ROLLBACK`) without mutating any row. No booking, outbox, or config data is ever written by the health check.
- **D-72:** The calendar-reachability check calls the injected `CalendarProvider::busy_read` over a narrow window (now → now+1h) wrapped in a short timeout (5 s). `NoopProvider` (calendar-less install) reports `not_configured`. `CalendarHealth::Healthy` → `reachable`; `Partial` → `degraded`; `Unreachable` or `Err` → `unreachable`.

### DEPLOY-04 — systemd + deploy docs
- **D-73:** `deploy/bookie.service` is a hardened systemd unit: non-root `User=bookie`, `ProtectSystem=strict`, `ReadWritePaths` limited to the DB directory, `Restart=on-failure`, and `ExecStart` pointing at the installed binary + config path.
- **D-74:** `docs/DEPLOY.md` covers: static binary install, systemd setup, the Docker image, **backup procedure** (SQLite `.backup` or file copy with WAL checkpoint), and the explicit warning **"DB on local disk — WAL breaks on NFS"**.

### Verification
- **D-75:** TDD for `/healthz`: failing tests first (`tests/healthz.rs`), then implementation, then GREEN. Full gate before stopping: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (full suite). Exact test counts reported.
- **D-76:** Honesty requirement: every command run and its output is reported. Anything not run (musl cross-build, docker build/run) is listed as **unverified** with the reason.

### Claude's Discretion
- Exact JSON field names, status-code mapping details, Dockerfile base image tags, systemd hardening directives, and doc structure are delegated to planning/execution while preserving D-66 through D-76 and existing project conventions.

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Product and scope
- `.planning/ROADMAP.md` — Phase 7 goal, DEPLOY-01..04 and four success criteria.
- `.planning/REQUIREMENTS.md` — DEPLOY section; traceability for this phase.
- `.planning/PROJECT.md` — locked stack, single-binary/SQLite constraints.

### Existing architecture and patterns
- `.planning/phases/06-host-dashboard-admin-auth/06-CONTEXT.md` — decisions D-51..D-65, conventions.
- `.planning/phases/06-host-dashboard-admin-auth/06-VERIFICATION.md` — verification format to mirror.
- `src/http/mod.rs` — `AppState`, `build_router`, rate-limiter wrap (TM-P1-02).
- `src/http/cron.rs` — JSON endpoint pattern (unauthenticated infra-style route with own auth).
- `src/calendar/mod.rs` — `CalendarProvider` trait, `CalendarHealth`, `BusyRead`, `NoopProvider`.
- `src/db/mod.rs` — `Store`, `pool()`, WAL mode, embedded migrations.
- `tests/common/mod.rs` — test harness: `router_for`, `router_with_calendar`, `FakeProvider`, `get`.
- `tests/cron_endpoint.rs` — JSON endpoint acceptance-test pattern.
- `Cargo.toml` — reqwest/rustls/webpki-roots/lettre feature notes.

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `AppState` carries `store: Arc<Store>`, `cfg: Arc<RuntimeConfig>`, `calendar: Arc<dyn CalendarProvider>`, `clock: fn() -> DateTime<Utc>` — everything `/healthz` needs is already injected.
- `CalendarProvider::busy_read` returns `Result<BusyRead, ProviderError>` with `CalendarHealth` verdict — the healthz calendar check maps directly onto this.
- `Store::pool()` exposes the `SqlitePool` for the DB-writable probe.
- `build_router` applies the SEC-03 rate limiter as the outermost layer — `/healthz` must be merged **after** that layer so probes are never rate-limited.
- `tests/common/mod.rs` provides `router_with_calendar` (inject any `CalendarProvider`), `FakeProvider::healthy()` / `FakeProvider::unreachable()`, and `get()` for HTTP assertions.

### Established Patterns
- Library modules do not import Axum; only `http/` and the binary do.
- JSON endpoints use `axum::Json` + `serde_json::json!` (see `src/http/cron.rs`).
- Tests use `tower::ServiceExt::oneshot` against the production router.
- Secrets never appear in logs, Debug output, or response bodies.

### Integration Points
- New `src/http/healthz.rs` handler joins the `http/` module tree.
- `build_router` in `src/http/mod.rs` restructured to merge `/healthz` outside the rate-limiter layer.
- New `tests/healthz.rs` acceptance suite.
- New `scripts/build-static.sh`, `Dockerfile`, `deploy/bookie.service`, `docs/DEPLOY.md`.

</code_context>

<specifics>
## Specific Ideas

No external visual reference. The `/healthz` JSON payload and status-code contract are defined in D-69 through D-72 above.

</specifics>

<deferred>
## Deferred Ideas

- Multi-arch container manifest (buildx) — single-arch images per target are sufficient for v1.
- Built-in TLS serving via axum-server — deferred per STACK.md.
- Kubernetes manifests / Helm chart — the systemd unit and Dockerfile are the v1 deploy surfaces.
- Automated musl cross-build in CI — the build script is provided; CI integration is a future task.

</deferred>

---

*Phase: 7-Packaging & Deploy Proof*
*Context gathered: 2026-12-19 via autonomous yolo defaults*
