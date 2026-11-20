# Phase 1: Walking Skeleton — End-to-End Booking - Pattern Map

**Mapped:** 2026-11-20
**Analog repos:** `/home/c/Projects/Dev/MoriNet` (single crate, lib+bin, axum 0.8 + sqlx 0.8 + SQLite WAL + TOML config), `/home/c/Projects/Dev/SaussuNet` (cargo workspace: `saussunet-core` lib + `saussunet` bin, same stack family)
**Files analyzed:** 20 (Phase 1 scope of the ARCHITECTURE.md folder sketch)
**Analogs found:** 12 role-match / 20 — 8 surfaces are NO ANALOG (see final section)

> **Analog caveat:** both analogs are on **sqlx 0.8** (MoriNet `Cargo.toml:29`, SaussuNet workspace dep). Bookie locks **sqlx 0.9.1** — every excerpt below is 0.8 code; the "sqlx 0.8 → 0.9 port notes" section lists what must change. Neither analog uses askama, rust-embed, htmx, argon2, the `config` crate, chrono, or icalendar — those surfaces are established fresh here (flagged NO ANALOG).

---

## File Classification

| New File (Phase 1 scope) | Role | Data Flow | Closest Analog | Match quality |
|---|---|---|---|---|
| `Cargo.toml` (lib+bin or workspace) | config | — | SaussuNet workspace (`crates/saussunet-core` + `crates/saussunet`); MoriNet `[lib]`+`[[bin]]` split (`Cargo.toml:10-16`) | exact (layout) |
| `src/main.rs` (CLI: `serve`, `hash-password`, `--version`; boot wiring) | controller (entry) | request-response (boot → serve) | MoriNet `src/main.rs:12-64` (clap) + `:150-270` (serve wiring); SaussuNet `crates/saussunet/src/main.rs:165,228-233` | exact |
| `src/config.rs` (D-01/D-02 TOML + env) | config | file-I/O | MoriNet `src/config.rs:27-50,208,295-340`; SaussuNet `crates/saussunet-core/src/config.rs:11-27,276,344,442-458` | role-match (**divergent**: analogs use `toml`+serde+manual env-wins; Bookie locks `config` 0.15) |
| `src/db/mod.rs` (pool + WAL + embedded migrations) | store | CRUD | SaussuNet `crates/saussunet-core/src/store/mod.rs:40-102` | exact |
| `src/db/models.rs` (row structs + queries) | model | CRUD | MoriNet `src/store.rs:14-104,131-175` | exact |
| `migrations/000N_*.sql` (full v1 schema) | migration | — | MoriNet `migrations/0001_users.sql`, `0003_tokens.sql`; SaussuNet `migrations/0001_vaults.sql` | role-match (**no partial unique index exists in either analog** — see NO ANALOG) |
| `src/http/mod.rs` (AppState + router assembly) | controller | request-response | MoriNet `src/server.rs:186-200,202-231,296-322`; SaussuNet `crates/saussunet/src/http.rs:30-56` | exact |
| `src/http/public.rs` (`/h/{host}/{event}` GET, book POST, confirmation, .ics) | controller | request-response + CRUD | MoriNet `src/server.rs:202-216` (public routes), `:110-125` (page render), `:472` (Set-Cookie) | role-match (SSR shape; templating diverges) |
| `src/http/middleware.rs` (per-IP rate limit, 429 + Retry-After) | middleware | request-response | MoriNet `src/api.rs:212-235` (`api_rate_check`) + `:262-278` (429 + Retry-After in middleware) | role-match (per-token → per-IP) |
| `src/availability/engine.rs` (pure slot computation) | service (pure) | transform | **NO ANALOG** | none |
| `src/availability/rules.rs` (weekly hours, overrides, rule types) | model (pure) | transform | **NO ANALOG** | none |
| `src/availability/tz.rs` (DST gap/ambiguous policy, local+zone math) | utility (pure) | transform | **NO ANALOG** (neither analog uses chrono/chrono-tz at all) | none |
| `src/booking/service.rs` (BEGIN IMMEDIATE claim tx, video link, token rows) | service | CRUD (transactional) | SaussuNet `crates/saussunet-core/src/store/jobs.rs:99-106` (claim-in-transaction) | role-match (no `begin_immediate`, no unique-violation handling in analogs) |
| `src/booking/error.rs` (domain errors → HTTP) | utility | — | SaussuNet `crates/saussunet-core/src/error.rs:11-80`; MoriNet `src/api.rs` `problem()` RFC 9457 helper | role-match |
| `src/calendar/mod.rs` (`CalendarProvider` trait stub + fake) | provider | — | MoriNet `src/email.rs` `EmailSender` trait + `InMemorySender` injected via `build_router_with_email` (`src/server.rs:186-200`) | role-match (trait + test-fake seam) |
| `templates/*.html` (askama 0.16: slot page, confirmation, 404, 429 per UI-SPEC) | component | request-response | **NO ANALOG** (closest: MoriNet hand-written `app_page`/`LOGIN_HTML`, `src/server.rs:73-125`) | none |
| `static/` embedded CSS + vendored `htmx.min.js` (rust-embed) | asset | request-response | MoriNet `src/server.rs:68` (`include_str!`) + `:221-229` (assets route) | role-match (rust-embed itself unused in analogs) |
| `src/ics.rs` (on-the-fly .ics via icalendar 0.17) | utility | transform | **NO ANALOG** | none |
| `src/video.rs` (jitsi/custom URL templating, D-09) | utility (pure) | transform | **NO ANALOG** | none |
| `bookie hash-password` (argon2 0.6) | controller (CLI) | file-I/O | MoriNet bcrypt shape: `src/store.rs:140` (hash), `:186-196` (verify) — **different crate** | role-match |
| Tests: DB harness, router tests, acceptance (boot→book→read-back) | test | — | MoriNet `src/store.rs:2044-2046` (`connect_memory`); SaussuNet `crates/saussunet/Cargo.toml:24-25` (`tower::ServiceExt::oneshot`), `crates/saussunet-core/tests/phase1_acceptance.rs:209-215` (WAL assertion) | exact |

---

## Pattern Assignments

### `src/main.rs` (entry, boot wiring)

**Analog:** MoriNet `src/main.rs` + SaussuNet `crates/saussunet/src/main.rs`

**CLI shape** (MoriNet `main.rs:12-64`, clap derive, `serve --config` with default path):
```rust
#[derive(Parser, Debug)]
#[command(name = "morinet", version, about = "...", long_about = None)]
struct Cli { #[command(subcommand)] command: Option<Command> }

#[derive(Subcommand, Debug)]
enum Command {
    Serve {
        /// Path to the config.toml
        #[arg(long, default_value = "./config.toml")]
        config: PathBuf,
        ...
```
Port: `bookie serve --config <path>` maps 1:1 (D-02). Add `hash-password` subcommand in the same enum (MoriNet has no password helper — the `init` subcommand at `main.rs:31-44` is the shape for a non-serve utility command). `bookie --version` = clap built-in `version`.

**Boot order** (MoriNet `main.rs:150-153, 268-270`):
```rust
async fn serve(config_path: PathBuf, ...) -> anyhow::Result<()> {
    let file_cfg = morinet::config::load_config(&config_path)?;
    let rt = morinet::config::resolve(file_cfg.clone(), ...)?;
    ...
    let store = morinet::store::Store::connect(&data_dir.join("morinet.db")).await?;
    ...
    let app = morinet::server::build_router(rt, store);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    println!("morinet {} listening on http://{bind_addr}", version());
    axum::serve(listener, app).await?;
```
This is exactly CONTEXT's boot chain (config → DB open (WAL) → embedded migrations → scheduler stub → router → serve). MoriNet additionally shows the **seed-at-boot** idiom (`ensure_admin`, `seed_vault`, `main.rs:160-176`) — port that shape for seeding `event_types` / `availability_rules` from config (D-01, success criterion 3). Best-effort steps use the warn-don't-abort pattern (`main.rs:177-181`: `if let Err(e) = ... { eprintln!("warning: ...") }`); schema/config failures abort loudly.

SaussuNet's bin (`main.rs:165, 228-233`) shows the same wiring through a shared `boot_open(&rt)` fn (`saussunet-core/src/lib.rs:38-46`) — **adopt this**: one `bookie_core::boot_open(cfg) -> (Store, ...)` used by `serve`, tests, and future commands, per SaussuNet's "tests drive the exact production sequence" discipline (`lib.rs:30-32` comment).

Runtime bootstrap when no `#[tokio::main]`: MoriNet `main.rs:84-87` — `tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(serve(...))`.

### `src/config.rs` (config, file-I/O)

**Analog:** MoriNet `src/config.rs`, SaussuNet `crates/saussunet-core/src/config.rs` — **DIVERGENT**: both analogs parse TOML with the `toml` crate + serde and override env manually; Bookie locks `config` 0.15 with `BOOKIE__SECTION__KEY` (D-02). Keep the analogs' **two-stage shape** (raw `FileConfig` → validated `RuntimeConfig`), swap the loader internals.

**Two-stage struct** (SaussuNet `config.rs:11-27`):
```rust
#[derive(Debug, Clone, Deserialize, Default)]
pub struct FileConfig {
    #[serde(default)]
    pub server: ServerSection,
    #[serde(default)]
    pub storage: StorageSection,
    ...
    #[serde(default)]
    pub watch: Vec<WatchSection>,
}
```
Every section `#[serde(default)]` + per-field `#[serde(default = "fn")]` so **every section parses when absent** (D-01 requires `[smtp]`/`[[caldav]]` accepted-but-inert — same trick). `[[event_types]]` maps to the `Vec<WatchSection>` pattern (`config.rs:23-26,121-137`).

**Env-wins discipline** (MoriNet `config.rs:205-209`):
```rust
/// Env value that counts as set: present AND not blank after trimming
/// (Phase 12 lesson — a set-but-blank env must never shadow the file value).
fn env_nonblank(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|s| !s.trim().is_empty())
}
```
and SaussuNet `config.rs:276,344-348` — note the analog **already uses the double-underscore convention** (`SAUSSUNET_LLM__API_KEY`), so `BOOKIE__SECTION__KEY` naming is consistent with owner practice. With the `config` crate this becomes `Environment::with_prefix("BOOKIE").separator("__")`; port the *tests* anyway (blank-env-must-not-shadow, env-wins-over-file — MoriNet `config.rs:399,541`, SaussuNet `config.rs:547-575`).

**Fail-fast validation at resolve** (SaussuNet `config.rs:330-340`): zero/nonsense numerics rejected in `resolve()` with the offending key named in the message. Port for `duration`, `duration > 0`, bind addr parse, IANA zone validity (validate host zone against `chrono-tz` at boot — PITFALLS 1: reject unknown zones at the boundary).

**Load helpers** (SaussuNet `config.rs:442-458`): `load_config(path)` keeps the path in the error string; `load_config_or_default` falls back to `FileConfig::default()` when absent — port for D-02's `./config.toml` → `/etc/bookie/config.toml` search order.

**Secret-safe Debug** (SaussuNet `config.rs:60-81`): `SecretString` newtype rendering `***` in `Debug`, with a test proving `format!("{rt:?}")` never leaks (`config.rs:613-629`). Port for `[admin].password_hash` and the inert `[smtp]`/`[[caldav]]` credential fields.

### `src/db/mod.rs` (store, CRUD) — **the closest analog in either repo**

**Analog:** SaussuNet `crates/saussunet-core/src/store/mod.rs:40-102` (verbatim, sqlx 0.8):
```rust
pub async fn connect(db_path: &Path) -> Result<Self> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| crate::error::CoreError::Io { ... })?;
    }
    let opts =
        SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=rwc", db_path.display()))?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(opts)
        .await?;
    run_migrations(&pool).await?;
    Ok(Self { pool })
}
```
Port verbatim (adjust to sqlx 0.9 API — see port notes). The `foreign_keys(true)` comment (`store/mod.rs:37-39`) is load-bearing: FKs declared in migrations are dead without it per-connection.

**Embedded migrations** (SaussuNet `store/mod.rs:94-102`):
```rust
async fn run_migrations(pool: &SqlitePool) -> Result<()> {
    sqlx::migrate!("../../migrations")
        .run(pool)
        .await
        .map_err(|e| crate::error::CoreError::Store(sqlx::Error::Migrate(Box::new(e))))
}
```
Plus the trap comment at `store/mod.rs:57-61`: `sqlx::migrate!` resolves **relative to the calling crate** — in a workspace with root-level `migrations/`, the path is `../../migrations`, and a test asserts every table lands so a wrong path can never silently embed nothing. MoriNet (single crate) uses `sqlx::migrate!("./migrations")` (`store.rs:117`).

**In-memory test store** (SaussuNet `store/mod.rs:75-86`, MoriNet `store.rs:121-129`): `sqlite::memory:`, WAL omitted (memory DBs can't use it), and the W-5 review note (`store/mod.rs:68-74`): pin the memory pool to one connection because sqlx 0.8 parses `sqlite::memory:` with shared cache — **re-verify this assumption on 0.9** (port notes #5).

### `src/db/models.rs` (model, CRUD)

**Analog:** MoriNet `src/store.rs`. Row structs are plain `#[derive(Debug, Clone)]` structs (`store.rs:14-62`), queries are runtime `sqlx::query_as("SELECT ...")` with tuple or struct rows and `.bind()` params — **no `query_as!` compile-time macros anywhere** (keeps `sqlx prepare`/`sqlx.toml` out of the picture; see port notes #2). Idempotent-seed pattern to copy for config→DB seeding (`store.rs:131-146` `ensure_admin`, `:149-175` `seed_vault`): SELECT-then-INSERT/UPDATE, `datetime('now')` for timestamps.

### `migrations/000N_*.sql` (migration)

**Analog style (both repos, identical):** zero-padded 4-digit sequence + snake_case name, `NNNN_name.sql` (`MoriNet/migrations/0001_users.sql` … `0014_stats_observability.sql`; `SaussuNet/migrations/0001_vaults.sql` … `0009_watch_state.sql`). Header comment block explaining *why*, then `CREATE TABLE IF NOT EXISTS`, `INTEGER PRIMARY KEY AUTOINCREMENT`, `TEXT NOT NULL DEFAULT (datetime('now'))`, `CHECK (col IN (...))` vocab locks, `REFERENCES ... ON DELETE CASCADE`.

Closest constraint precedents (verbatim):
- `MoriNet/migrations/0001_users.sql:4` — `email TEXT NOT NULL UNIQUE,`
- `MoriNet/migrations/0003_tokens.sql:6` — `token_hash TEXT NOT NULL UNIQUE,` (with the comment at `:2-3`: "Tokens are stored HASHED (sha256 hex) — the plaintext only exists in the email link" — the Phase 3 `booking_tokens` precedent)
- `MoriNet/migrations/0012_user_identities.sql:22` — `UNIQUE(provider, iss, sub),` (composite table-level UNIQUE)
- `MoriNet/migrations/0001_users.sql:6` — `role TEXT NOT NULL DEFAULT 'reader' CHECK (role IN ('admin', 'reader')),` (status-vocab precedent for `bookings.status`)

**NO ANALOG for the partial unique index** — no `CREATE UNIQUE INDEX ... WHERE` exists in either analog's migrations. The planner establishes `CREATE UNIQUE INDEX ux_bookings_slot ON bookings(event_type_id, local_start) WHERE status IN ('pending','confirmed');` fresh (ARCHITECTURE Pattern 2 / PITFALLS 9), with the analogs' header-comment style explaining the invariant. Also fresh: the outbox/token tables (consumers land Phases 3–5; MoriNet's `reset_tokens`/`invitations` at `0003_tokens.sql` are the closest vocabulary for the token table).

### `src/http/mod.rs` (AppState + router assembly)

**Analog:** MoriNet `src/server.rs:186-200, 202-231, 296-322` + SaussuNet `crates/saussunet/src/http.rs:30-56`.

**AppState** (MoriNet — `Arc<struct>` with codec/config/store; SaussuNet — `#[derive(Clone)]` struct with `Arc<Store>`):
```rust
// MoriNet server.rs:186-199
pub fn build_router_with_email(cfg: RuntimeConfig, store: Store, email: Arc<dyn EmailSender>) -> Router {
    let state: SharedState = Arc::new(AppState {
        codec: SessionCodec::new(cfg.cookie_secret.clone()),
        cfg, store, email,
        api_rate: std::sync::Mutex::new(std::collections::HashMap::new()),
        ...
```
```rust
// SaussuNet http.rs:29-38
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub vault: Arc<Vault>,
    ...
}
```
Bookie `AppState { pool/store, cfg, clock (injected for tests), rate map }` — the `api_rate: Mutex<HashMap<..>>` field is the rate-limiter state precedent (see middleware section). The `email: Arc<dyn EmailSender>` injection point is the precedent for the Phase 1 `CalendarProvider` stub + injected fake clock.

**Route groups + mounting** (MoriNet `server.rs:202-216` public group; `:296-322` group merge):
```rust
    let public = Router::new()
        .route("/health", get(health))
        .route("/login", get(login_form).post(login_submit))
        ...
    public
        .merge(protected)
        .merge(admin)
        ...
```
Phase 1 has only a public group: `.route("/h/{host_slug}/{event_slug}", get(slot_page))`, `.route("/h/{host_slug}/{event_slug}/book", post(book))`, confirmation + `.ics` routes. Note axum 0.8 path syntax `{param}` (visible at `server.rs:216` `/reset/{token}`) — the analogs are already on axum 0.8, matching the locked 0.8.9. SaussuNet's base-path nesting (`http.rs:44-56`, routes defined bare then `Router::new().nest(&base_path, app)`) is the pattern if a configurable base path is wanted (D-01 `base_url`).

**Serve** (MoriNet `main.rs:268-270`): `TcpListener::bind(&bind_addr)` + `axum::serve(listener, app)` — plain HTTP bind, TLS behind a proxy (STACK "If TLS termination is external" variant).

### `src/http/public.rs` (controller, request-response)

**Analog:** MoriNet public handlers + page shell. **Templating diverges** (askama replaces hand-written HTML), but the handler shape ports:

**Handler → response shape** (SaussuNet `http.rs:68-105`): validate input → early-return `(StatusCode, msg).into_response()` on rejection with a `tracing::info!(method, path, status, ...)` log line carrying **no bodies/PII** (`http.rs:9` "Logging carries method, path, status and job id only — never bodies" — port for attendee name/email logging), success as `(StatusCode::ACCEPTED, Json(...)).into_response()`.

**Form + cookie patterns** (MoriNet): `Form<T>` extraction, `Redirect::to` after successful POST (PRG), Set-Cookie construction (`server.rs:472`):
```rust
"{}={token}; HttpOnly; Path=/; SameSite=Lax",
```
The visitor-timezone cookie (D-04) is the same construction **without** `HttpOnly` is wrong — the tz cookie must be JS-readable to be set by the inline `Intl` snippet, so it is deliberately *not* HttpOnly (unlike MoriNet's session cookie); planner should state that explicitly. Clear-cookie idiom at `server.rs:515` (`Max-Age=0`).

**Embedded CSS route** (MoriNet `server.rs:68` + `:221-229`) — the pre-rust-embed analog:
```rust
const STYLE_CSS: &str = include_str!("../assets/style.css");
...
        .route(
            "/assets/style.css",
            get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    STYLE_CSS,
                )
            }),
        )
```
rust-embed 8 (`axum-ex` feature) generalizes this to a whole `static/` dir (CSS + vendored `htmx.min.js`); the route-registration shape and content-type handling port as-is.

**HTML escaping:** askama 0.16 auto-escapes by default — replaces MoriNet's hand-rolled `html_escape` (`server.rs:1201-1206`), which exists only because the analog hand-builds HTML with `format!`. MoriNet's rule ports as a *discipline*: "Every handler-generated page MUST go through this" (`server.rs:103-105` on `app_page`) → Bookie rule: every page renders through the askama base layout (UI-SPEC tokens/nav).

### `src/http/middleware.rs` (middleware — rate limit, SEC-03)

**Analog:** MoriNet's hand-rolled fixed-window limiter — **there is no tower-http rate-limit feature; the analog pattern is the pattern**. `src/api.rs:212-235` (verbatim):
```rust
fn api_rate_check(
    map: &std::sync::Mutex<std::collections::HashMap<String, (u32, u64)>>,
    key: &str,
    now: u64,
) -> Result<(), u64> {
    let mut map = map.lock().expect("api_rate map mutex poisoned");
    map.retain(|_, (_, start)| *start + API_RATE_WINDOW_SECS >= now);
    let (count, start) = map.entry(key.to_string()).or_insert((0, now));
    if now.saturating_sub(*start) >= API_RATE_WINDOW_SECS {
        *count = 1; *start = now;
    } else {
        *count += 1;
    }
    if *count > API_RATE_LIMIT {
        Err(API_RATE_WINDOW_SECS.saturating_sub(now.saturating_sub(*start)).max(1))
    } else { Ok(()) }
}
```
Key porting notes from its comments (`api.rs:207-211`): the std Mutex is acquired and released synchronously — **never held across an await**; `now` is injected so unit tests control the clock (`api.rs:1562-1594` are the unit tests to port). Enforcement site (`api.rs:262-278`): middleware `from_fn_with_state`, check **before the handler**, on 429 insert `RETRY_AFTER` header + a closed-vocabulary problem body. Bookie differences the planner must establish: key = **client IP** (not token hash), and per PITFALLS security table — only trust `X-Forwarded-For` when a trusted-proxy is configured (default: socket IP). 429 page per UI-SPEC Page 4 (HTML, not problem+json, for browser routes).

### `src/booking/service.rs` (service, transactional CRUD)

**Analog:** SaussuNet `store/jobs.rs:99-106` — claim-in-one-transaction:
```rust
    /// Single transaction (SQLite serializes writers; `busy_timeout(5s)`
    ...
        let mut tx = self.pool.begin().await?;
```
and the completion guard pattern (`jobs.rs:175-186`: update carries `status='claimed' AND claim_token=?` so a stale worker can't clobber). **Divergences to establish fresh:** (a) ARCHITECTURE Pattern 2 wants `BEGIN IMMEDIATE` — analogs only use `pool.begin()` (deferred); verify sqlx 0.9 surface (port notes #4); (b) analogs never *handle* a UNIQUE violation — Bookie must match `sqlx::Error::Database` for `constraint`/code 2067 (`SQLITE_CONSTRAINT_UNIQUE`) and map to domain `SlotTaken` → 409; no analog excerpt exists, planner writes it from sqlx docs; (c) overlap re-check inside the same tx (ARCHITECTURE Pattern 2) is fresh code. Everything else ports: `Store` methods own all SQL, handlers call service fns, domain errors returned not panics.

### `src/booking/error.rs` (utility — domain errors → HTTP)

**Analog:** SaussuNet `error.rs:11-80` — `#[derive(Debug, Error)] pub enum CoreError` with `#[error("...")]` Display strings, `#[from] sqlx::Error` for store variants, `pub type Result<T> = std::result::Result<T, CoreError>;`, and the display-safety rule (`error.rs:41-44`): variants carry **only pre-sanitized strings** so nothing secret rides Display into logs. Library returns typed errors; `anyhow` stays at the binary boundary (`error.rs:1-5` comment). HTTP mapping itself: MoriNet's `problem()` RFC 9457 helper (`api.rs:25-56` `ApiReadError` enum → closed-vocabulary codes) for JSON endpoints; UI-SPEC Page 3/4 HTML pages for browser routes. Bookie: `BookingError { SlotTaken, OutsideWindow, UnknownEvent, ... }` + `impl IntoResponse` in `http` layer (booking crate stays axum-free — SaussuNet's lib-has-no-axum split, `saussunet-core` "ZERO HTTP deps").

### `src/calendar/mod.rs` (`CalendarProvider` trait stub + fake)

**Analog:** MoriNet's `EmailSender` trait with `InMemorySender` test fake, injected through `build_router_with_email(cfg, store, email: Arc<dyn EmailSender>)` (`server.rs:186-200`) — the exact "trait + inject fake at router build" seam ARCHITECTURE mandates for `CalendarProvider`. Phase 1 impl: a `NoopProvider` returning empty busy intervals (calendar-blind) so Phase 2 plugs in without reshaping.

### Tests (test harness)

- **DB tests:** MoriNet `store.rs:2044-2046` — `async fn store() -> Store { Store::connect_memory().await.expect("memory store") }` + `#[tokio::test]` per behavior (`:2049+` `migrations_create_tables` asserts every table queryable — port and extend to all v1 tables + the partial index via `PRAGMA index_list`/`EXPLAIN`).
- **Router tests:** SaussuNet `crates/saussunet/Cargo.toml:24-25` — "Router-level tests drive the axum app via `tower::ServiceExt::oneshot`" (dev-dep `tower = { version = "0.5", features = ["util"] }`). Stable fallback vs the RC `axum-test` in STACK — use oneshot.
- **Acceptance (walking skeleton slice):** SaussuNet `crates/saussunet-core/tests/phase1_acceptance.rs:209-215` —
```rust
    let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
        ...
    assert_eq!(mode.to_lowercase(), "wal", "WAL on the live DB");
```
Port verbatim + extend: boot temp-dir binary → config → migrate → POST book → GET slot page shows the taken slot gone (CONTEXT acceptance slice). DST test suite (D-07: EU/US transitions + Asia/Kolkata) has **no analog** — pure unit tests in `availability/tz.rs`.
- **Env-mutating config tests:** serialize behind a static `Mutex` (SaussuNet `config.rs:464-466` `ENV_LOCK` — "cargo runs tests in parallel threads; env is shared").

---

## Shared Patterns

### Error taxonomy + display-safety
**Source:** SaussuNet `crates/saussunet-core/src/error.rs:1-80`. **Apply to:** `booking/error.rs`, `config.rs`, `db/`. Typed `thiserror` enum in the lib, `anyhow` only in `main.rs`; error variants carry only pre-sanitized strings; `#[from] sqlx::Error` for store ops.

### Logging discipline
**Source:** SaussuNet `http.rs:9,72,94,102` — `tracing::info!(method = ..., path = ..., status = ..., ...)` structured fields, **never request bodies / PII**. **Apply to:** all handlers. `tracing` + `tracing-subscriber` (locked STACK) initialized in `main.rs` (SaussuNet bin Cargo.toml:19-20).

### Boot-fail vs boot-warn split
**Source:** MoriNet `main.rs:160-188` — schema/config failures abort; best-effort steps (prunes, seeds) `if let Err(e) = ... { eprintln!("warning: ...") }`. **Apply to:** `main.rs` boot chain (migration failure = abort; scheduler stub = no-op).

### Secret hygiene
**Source:** SaussuNet `config.rs:60-81,613-629` — `SecretString` newtype + Debug-redaction test. **Apply to:** `[admin].password_hash`, inert `[smtp]`/`[[caldav]]` fields.

### Idempotent seed-at-boot
**Source:** MoriNet `store.rs:131-146` (`ensure_admin`), `main.rs:160-176` call sites. **Apply to:** config→DB seeding of `event_types`, `availability_rules`, `date_overrides` (D-01; dashboard CRUD Phase 6).

### Injected clock
**Source:** MoriNet `api_rate_check(map, key, now)` + `unix_now()` helper (`server.rs:157-161`, `api.rs:212-235` tests inject `now`). **Apply to:** `availability/engine.rs` (ARCHITECTURE Pattern 1 requires it), rate limiter, booking min-notice validation.

---

## sqlx 0.8 → 0.9 port notes (verified against analog code)

Each item = what the analogs do on 0.8 + what the planner must verify/change on 0.9.1:

1. **`sqlx::migrate!` + `Migrator::run` error type** — SaussuNet `store/mod.rs:94-102` wraps `MigrateError` into `sqlx::Error::Migrate(Box::new(e))` with the comment "sqlx 0.8 returns `MigrateError` (not `sqlx::Error`) here". STACK.md flags "Migrate trait changes" in 0.9 — re-verify the `run()` return type and the `sqlx::Error::Migrate` variant shape before porting this conversion verbatim.
2. **`sqlx.toml` / offline config** — feature `sqlx-toml`, off by default (STACK compat table). Neither analog uses compile-time query macros (`query!`/`query_as!` appear nowhere; all queries are runtime `sqlx::query`/`query_as` with tuples/`FromRow`), so **Bookie should stay macro-free and never need `sqlx.toml`/`cargo sqlx prepare`** — planner should make "no `query_as!` macros" an explicit constraint, otherwise the offline-data workflow lands unrequested.
3. **`SqlSafeStr` query args** — 0.9 restricts implicit string coercion in query *text*. Analog excerpts all interpolate only static literals into `sqlx::query(...)` and pass data via `.bind()` (e.g. MoriNet `store.rs:133-136`), which is unaffected; the rule to port as a hard convention: **never `format!` user data into SQL** (the analogs already comply).
4. **`BEGIN IMMEDIATE`** — ARCHITECTURE Pattern 2 writes `pool.begin_immediate()`, but both analogs only ever call `pool.begin()` (SaussuNet `jobs.rs:106,186`; MoriNet uses implicit single-statement writes). `begin_immediate` is not exercised by any analog — verify it exists in sqlx 0.9's SQLite API at implementation time; fallback is `conn.begin_with("BEGIN IMMEDIATE")` or executing `BEGIN IMMEDIATE` manually on a checked-out connection.
5. **`sqlite::memory:` shared-cache** — SaussuNet `store/mod.rs:66-74` documents 0.8 behavior ("sqlx 0.8 parses `sqlite::memory:` with shared cache") and pins the test pool to one connection defensively. Re-verify on 0.9; keep the one-connection pin regardless (it's version-proof by their own reasoning).
6. **Feature names** — MoriNet uses `sqlx { features = ["sqlite", "runtime-tokio", "migrate"] }` (`Cargo.toml:29`); STACK locks `--features sqlite,chrono,runtime-tokio-rustls` for 0.9.1 — feature set differs (`runtime-tokio` → `runtime-tokio-rustls`; `migrate` implied/renamed?). Planner pins exact 0.9.1 feature names from the crate manifest, not from the analog Cargo.toml.
7. **MSRV + chrono forcing** — 0.9 needs Rust ≥1.94 (have 1.100) and STACK documents forcing `chrono` when `time` could also be enabled. Analogs already standardize on `chrono` (SaussuNet workspace dep) and never pull `time` — keep chrono project-wide (also required by `icalendar`'s `chrono-tz` feature).
8. **sqlx-cli** — STACK: install without `--locked` (sqlx no longer tracks Cargo.lock). Only needed for ad-hoc `sqlx migrate add`; binary self-migrates via embedded `Migrator`, so CI need not install it.

---

## NO ANALOG (planner establishes these fresh — do not copy a donor shortcut)

| Surface | Why no analog | Starting point |
|---|---|---|
| **askama 0.16 templates** | Neither repo uses any template engine — MoriNet hand-builds HTML with `format!` + `html_escape` (`server.rs:73-125,1201-1206`); SaussuNet serves JSON only. askama 0.16 is itself breaking vs 0.14/0.15 (macros split into `askama_macros`, STACK compat table). | UI-SPEC pages 1-4 as `templates/{base,slot,confirmation,error,rate_limited}.html`; verify askama 0.16's axum `IntoResponse` integration feature at implementation time (not in STACK's feature list). |
| **rust-embed embedded assets** | Analogs use single-file `include_str!` (MoriNet `server.rs:68`); `rust-embed` appears in neither Cargo.toml. | `#[derive(RustEmbed)] #[folder = "static/"]` + `axum-ex` feature (STACK); MoriNet assets route (`server.rs:221-229`) is the serving-shape fallback. |
| **htmx 4 vendored JS + day switching** | No JS beyond a zoom script in MoriNet; no htmx anywhere. | Vendor `htmx.min.js` 4.0.2 into `static/`; UI-SPEC "Day switching (D-03)" + "htmx loading & error affordances" define the contract. |
| **Visitor tz auto-detect (`Intl`) + override cookie** | No client-side JS pattern in analogs; MoriNet cookies are server-signed session only (`session.rs`). | UI-SPEC "Timezone detection & override (D-04)"; cookie deliberately **not** HttpOnly (JS must set it) — contrast with MoriNet `server.rs:472`. |
| **Partial unique index (double-booking guard)** | No `CREATE UNIQUE INDEX ... WHERE` in either repo's migrations; closest is plain/composite `UNIQUE` (`0001_users.sql:4`, `0012_user_identities.sql:22`). | ARCHITECTURE Pattern 2 + PITFALLS 9; fresh migration + a test that a second active insert fails. |
| **`BEGIN IMMEDIATE` claim tx + UNIQUE-violation → 409 mapping** | Analogs use `pool.begin()` and never catch constraint violations. | sqlx 0.9 docs at implementation time (port notes #4); ARCHITECTURE Pattern 2 pseudocode. |
| **Pure availability engine / DST math (chrono-tz)** | Neither analog uses chrono-tz or does any wall-clock/timezone logic; D-07 gap/ambiguous policy is bookie-original. | ARCHITECTURE Pattern 1 signature + PITFALLS 1-2 test matrix (EU/US transitions, Asia/Kolkata). |
| **icalendar 0.17 .ics generation (D-05)** | No icalendar in either repo. | `icalendar` + `chrono-tz` feature; DTSTART with `TZID` + VTIMEZONE, never `Z` (PITFALLS 1). |
| **argon2 password hashing + `hash-password` CLI** | MoriNet uses **bcrypt** (`store.rs:140,195`); argon2 appears nowhere. Same shape (hash at rest, verify on login, cost knob for tests — `store.rs:10-12` `TEST_BCRYPT_COST`), different crate (`argon2` 0.6, `password_hash` ecosystem, argon2id per PITFALLS security table). | Port MoriNet's hash/verify/test-cost idiom onto argon2's `PasswordHasher`/`PasswordVerifier` traits. |
| **`config` crate 0.15 with `BOOKIE__SECTION__KEY`** | Analogs use `toml` + serde + manual env-wins (see config section); the `config` crate appears in neither. | Keep two-stage FileConfig→RuntimeConfig shape; swap loader; port the env-wins/blank-env tests. |
| **Per-IP rate limiting on public routes** | MoriNet's limiter is per-**token** (`api.rs:212-235`); no IP extraction, no trusted-proxy handling anywhere. | Port the fixed-window fn + 429/Retry-After shape; key = socket IP; XFF only behind configured trusted proxy (PITFALLS security table); tower-http has **no** rate-limit layer — hand-roll is the sanctioned pattern. |
| **Video link templating (D-09 jitsi/custom `{code}`/`{slug}`)** | Nothing similar in either repo. | Pure fn + `rand` 0.10 (note breaking API vs 0.8 tutorials, STACK compat table). |
| **`tower-sessions`** (Phase 6, listed for completeness) | MoriNet hand-rolls HMAC cookie sessions (`session.rs:1-60`). | Out of Phase 1 scope. |

---

## Missing Dependencies / Features (not in locked STACK list)

Flagged for planner decision — none are hard blockers:

1. **`sha2` + `hex`** — MoriNet's rate-limiter key hashing (`api.rs:199-205` `token_key`) and hashed-token idiom (`migrations/0003_tokens.sql:2-3`). Phase 1 can key the limiter by raw IP (no hash needed), but Phase 3 `booking_tokens.token_hash` will need sha2; adding both now is cheap and matches owner pattern. Not in STACK list.
2. **`tower` dev-dependency with `util` feature** — `tower::ServiceExt::oneshot` router tests (SaussuNet `crates/saussunet/Cargo.toml:24-25`), the stable alternative to the RC `axum-test` STACK itself flags. STACK's install block omits it.
3. **`askama` axum-integration feature** — askama 0.16 exposes `Template` → axum `IntoResponse` behind a feature (verify exact name in 0.16 manifest); STACK's `cargo add askama@0.16` line has no features.
4. **`webpki-roots`** — STACK's cross-compile section says "add it" (rustls with zero system files) but it is absent from the install block; Phase 1 has no outbound TLS, so it can defer to Phase 2 — planner should record the deferral explicitly.
5. **tokio features** — MoriNet pins `["macros","rt-multi-thread","sync","net"]` (`Cargo.toml:18`); STACK says `tokio/full`. `sync` (Mutex/oneshot for the rate map + worker handoffs) and `time` (interval stub) must be on; `full` is acceptable but flag the tree-size constraint from PROJECT.md.
6. **`futures`/`async-trait`** — needed if the `CalendarProvider` trait uses async methods (MoriNet uses `async-trait` for `EmailSender`, `Cargo.toml:24`); STACK lists neither. Alternative: native async fn in traits (stable) — planner picks one explicitly.

---

## Metadata

**Analog search scope:** `/home/c/Projects/Dev/MoriNet/src` (24 files), `/home/c/Projects/Dev/MoriNet/migrations` (14), `/home/c/Projects/Dev/SaussuNet/crates/*/src` + `tests` (excl. target), both `Cargo.toml` sets, both `migrations/` dirs.
**Files scanned:** ~60 (grep-anchored reads on ~15 key files)
**Pattern extraction date:** 2026-11-20
**Method note:** `gsd-sdk query agent-skills gsd-pattern-mapper` returned empty; structure follows the pattern-mapper agent spec output format (`agents/gsd-pattern-mapper.md`).
