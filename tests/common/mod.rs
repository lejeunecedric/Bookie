//! Shared test harness: memory Store + router builder for
//! `tower::ServiceExt::oneshot` router tests (SaussuNet precedent).
#![allow(dead_code)]

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{DateTime, TimeZone, Utc};
use tower::ServiceExt;

use bookie::calendar::writer::NoopWriter;
use bookie::calendar::{
    BusyRead, CalendarHealth, CalendarProvider, Interval, NoopProvider, ProviderError,
};
use bookie::config::{
    AvailabilitySection, EventTypeDef, FileConfig, HostSection, RuntimeConfig, ServerSection,
    WeeklyHoursRaw, resolve,
};
use bookie::db::{Store, models};
use bookie::email::drain::DrainGate;
use bookie::email::manager::{ManagerSnapshot, SmtpManager};
use bookie::email::settings::SmtpSettings;
use bookie::http::middleware::RateState;
use bookie::http::{AppState, build_router};

/// Fixed clock: Monday 2026-12-07 08:00 UTC = 09:00 Europe/Paris (CET).
/// Deterministic slot grids for every router test.
pub fn fixed_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 7, 8, 0, 0).unwrap()
}

/// Test config: host Europe/Paris, one 30-min event type, Mon-Fri 09:00-17:00.
pub fn test_file_config() -> FileConfig {
    let weekly = ["monday", "tuesday", "wednesday", "thursday", "friday"]
        .iter()
        .map(|day| WeeklyHoursRaw {
            day: (*day).to_string(),
            start: "09:00".into(),
            end: "17:00".into(),
        })
        .collect();
    FileConfig {
        server: ServerSection {
            // 01-04: the regression spine hammers routes through one router
            // per test; the shared test config is permissive so the limiter
            // (default 30/60s) never trips it. tests/rate_limit.rs lowers
            // these explicitly per test.
            rate_limit_rpm: 100_000,
            ..Default::default()
        },
        host: HostSection {
            slug: "host".into(),
            display_name: "Test Host".into(),
            timezone: "Europe/Paris".into(),
            notify_email: None,
        },
        event_types: vec![EventTypeDef {
            slug: "30min".into(),
            title: "30 Minute Meeting".into(),
            description: "A quick call.".into(),
            duration_min: 30,
            slot_increment_min: 15,
            video: "none".into(),
            ..Default::default()
        }],
        availability: AvailabilitySection {
            weekly,
            date_overrides: Vec::new(),
        },
        ..Default::default()
    }
}

pub fn test_runtime_config() -> RuntimeConfig {
    resolve(test_file_config()).expect("test config resolves")
}

/// Memory store with the test config seeded (same seed fns production uses).
pub async fn memory_store_seeded(cfg: &RuntimeConfig) -> Store {
    let store = Store::connect_memory().await.expect("memory store");
    models::seed_event_types(store.pool(), &cfg.event_types)
        .await
        .expect("seed event types");
    models::seed_availability(store.pool(), &cfg.availability.weekly)
        .await
        .expect("seed availability");
    models::seed_date_overrides(store.pool(), &cfg.availability.date_overrides)
        .await
        .expect("seed overrides");
    store
}

pub fn router_for(store: Store, cfg: RuntimeConfig) -> Router {
    router_with_calendar(Arc::new(store), Arc::new(cfg), Arc::new(NoopProvider))
}

/// BOOK-06 state tests (02-05 Task 2): a provider with a CANNED BusyRead —
/// the engine and provider layers stay untouched; the fixture injects the
/// health verdict + intervals the render path consumes (research §7.5).
pub struct FakeProvider {
    pub read: BusyRead,
    pub calls: std::sync::atomic::AtomicUsize,
}

impl FakeProvider {
    /// Healthy, nothing busy — the full Phase 1 slot set renders.
    pub fn healthy() -> Self {
        Self {
            read: BusyRead {
                intervals: Vec::new(),
                health: CalendarHealth::Healthy,
            },
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// D-13 fail-closed verdict: calendar down, no fresh cache.
    pub fn unreachable() -> Self {
        Self {
            read: BusyRead {
                intervals: Vec::new(),
                health: CalendarHealth::Unreachable {
                    detail: "fixture: connection refused".into(),
                },
            },
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Healthy, busy across the whole fixture window — every day
    /// renders FullyBooked (PD-12 fail-closed shape, honest health).
    pub fn all_busy() -> Self {
        Self::busy_over(&[("2026-12-06T23:00:00Z", "2026-12-20T23:00:00Z")])
    }

    /// Healthy, busy on Monday 2026-12-07 only (Paris CET day bounds) —
    /// one FullyBooked day among bookable ones.
    pub fn monday_busy() -> Self {
        Self::busy_over(&[("2026-12-06T23:00:00Z", "2026-12-07T23:00:00Z")])
    }

    fn busy_over(ranges: &[(&str, &str)]) -> Self {
        let intervals = ranges
            .iter()
            .map(|(a, b)| {
                Interval::new(
                    DateTime::parse_from_rfc3339(a).unwrap().with_timezone(&Utc),
                    DateTime::parse_from_rfc3339(b).unwrap().with_timezone(&Utc),
                )
            })
            .collect();
        Self {
            read: BusyRead {
                intervals,
                health: CalendarHealth::Healthy,
            },
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

#[async_trait::async_trait]
impl CalendarProvider for FakeProvider {
    async fn busy_read(
        &self,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<BusyRead, ProviderError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(BusyRead {
            intervals: self.read.intervals.clone(),
            health: self.read.health.clone(),
        })
    }
}

/// Build the same frozen snapshot shape used in production, with a fake
/// transport and an explicit canonical sender/verification flag.
pub fn snapshot_with_sender(
    mail: Arc<dyn SmtpTransport>,
    sender: &str,
    verified: bool,
) -> ManagerSnapshot {
    let settings = SmtpSettings::new(
        "smtp.example.com".into(),
        587,
        sender.into(),
        None,
        None,
        false,
        verified,
    )
    .expect("synthetic smtp settings");
    ManagerSnapshot::with_transport(settings, mail)
}

/// Verified fake snapshot: email delivery is enabled with a canonical FROM.
pub fn verified_snapshot(mail: Arc<dyn SmtpTransport>) -> ManagerSnapshot {
    snapshot_with_sender(mail, "book@example.com", true)
}

/// AppState manager backed by the same coherent verified fake snapshot.
pub fn smtp_manager_for(mail: Arc<dyn SmtpTransport>) -> Arc<SmtpManager> {
    Arc::new(SmtpManager::new(verified_snapshot(mail)))
}

/// 02-03 seam: the same production router with an injected provider — the
/// CaldavProvider acceptance tests drive the real provider through it.
pub fn router_with_calendar(
    store: Arc<Store>,
    cfg: Arc<RuntimeConfig>,
    calendar: Arc<dyn bookie::calendar::CalendarProvider>,
) -> Router {
    let state = AppState {
        store,
        cfg,
        calendar,
        clock: fixed_now,
        rate: Arc::new(RateState::default()),
        login_rate: Arc::new(RateState::default()),
        // 04-06 seam: booking requests never send SMTP (seeding only,
        // PD-39), so default builders install a verified manager around a
        // recording fake; drain/cron tests use router_with_mail to observe sends.
        smtp_manager: smtp_manager_for(Arc::new(FakeTransport::default())),
        smtp_admin: Arc::new(bookie::http::admin::smtp::SmtpAdminState::default()),
        calendar_writer: Arc::new(NoopWriter),
        drain_gate: Arc::new(DrainGate::new()),
    };
    build_router(state)
}

/// 04-06 seam: the same production router with an observable transport fake —
/// drain/cron tests inject their own Arc<FakeTransport> through smtp_manager_for
/// and assert on recorded sends (ROADMAP criterion 4: visitor requests never send).
pub fn router_with_mail(
    store: Arc<Store>,
    cfg: Arc<RuntimeConfig>,
    mail: Arc<FakeTransport>,
) -> Router {
    let state = AppState {
        store,
        cfg,
        calendar: Arc::new(NoopProvider),
        clock: fixed_now,
        rate: Arc::new(RateState::default()),
        login_rate: Arc::new(RateState::default()),
        smtp_manager: smtp_manager_for(mail),
        smtp_admin: Arc::new(bookie::http::admin::smtp::SmtpAdminState::default()),
        calendar_writer: Arc::new(NoopWriter),
        drain_gate: Arc::new(DrainGate::new()),
    };
    build_router(state)
}

pub async fn get(app: &Router, uri: &str) -> (StatusCode, String) {
    let resp = app
        .clone()
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// GET returning status + response headers + body (for content-type /
/// content-disposition assertions).
pub async fn get_with_headers(
    app: &Router,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, axum::http::HeaderMap, String) {
    let mut builder = Request::builder().uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let resp = builder.body(Body::empty()).unwrap();
    let resp = app.clone().oneshot(resp).await.unwrap();
    let status = resp.status();
    let hdrs = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (status, hdrs, String::from_utf8_lossy(&bytes).to_string())
}

/// GET carrying a Cookie header (visitor-zone cookie tests).
pub async fn get_with_cookie(app: &Router, uri: &str, cookie: &str) -> (StatusCode, String) {
    let (status, _h, body) = get_with_headers(app, uri, &[("cookie", cookie)]).await;
    (status, body)
}

pub async fn post_form(
    app: &Router,
    uri: &str,
    form: &str,
) -> (StatusCode, String, Option<String>) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(form.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let location = resp
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = axum::body::to_bytes(resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        String::from_utf8_lossy(&bytes).to_string(),
        location,
    )
}

pub fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("bookie-test-{}-{}-{}", tag, std::process::id(), {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            N.fetch_add(1, Ordering::SeqCst)
        }));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ── 04-03 / PD-34: the SMTP transport test seam ────────────────────────────
// FakeTransport records sends IN MEMORY ONLY and never touches a real SMTP
// server; `inject_failure` flips sends to Err so the 04-06 drain and the
// 04-07 e2e suites can exercise retry / dead-letter paths without network.

/// Re-export so test files need one import for the whole seam.
pub use bookie::email::transport::{OutboundEmail, SmtpTransport, TransportError};

pub struct FakeTransport {
    /// Every send that was NOT failure-injected, in order.
    pub sends: std::sync::Mutex<Vec<OutboundEmail>>,
    /// When true, `send` returns Err(Connect) and records nothing.
    pub inject_failure: std::sync::atomic::AtomicBool,
}

impl FakeTransport {
    pub fn new() -> Self {
        Self {
            sends: std::sync::Mutex::new(Vec::new()),
            inject_failure: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Snapshot of the recorded sends (the mutex is never held across await).
    pub fn recorded(&self) -> Vec<OutboundEmail> {
        self.sends.lock().unwrap().clone()
    }

    pub fn count(&self) -> usize {
        self.sends.lock().unwrap().len()
    }

    /// Flip failure injection (04-06 retry / dead-letter tests).
    pub fn set_failure(&self, fail: bool) {
        self.inject_failure
            .store(fail, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Default for FakeTransport {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl SmtpTransport for FakeTransport {
    async fn send(&self, msg: OutboundEmail) -> Result<(), TransportError> {
        if self
            .inject_failure
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(TransportError::Connect);
        }
        self.sends.lock().unwrap().push(msg);
        Ok(())
    }
}

/// Arc-shared fake for AppState-style injection.
pub fn fake_transport() -> Arc<FakeTransport> {
    Arc::new(FakeTransport::new())
}

// ── 04-06: single-flight proofs ────────────────────────────────────────────
// A transport whose send() blocks until the test releases it, signalling
// entry first. Lets one test hold a DrainGate pass open while a second
// caller contends for it (PD-32: concurrent callers get already_running,
// passes never stack).

/// Watch `entered_rx` for the send to start, then `release_tx.send(())`
/// to let it finish. Dropping the sender unblocks the send too.
pub struct GatedHandle {
    pub entered_rx: tokio::sync::mpsc::UnboundedReceiver<()>,
    pub release_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

pub struct GatedTransport {
    entered: tokio::sync::mpsc::UnboundedSender<()>,
    release: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

pub fn gated_transport() -> (Arc<GatedTransport>, GatedHandle) {
    let (entered_tx, entered_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    (
        Arc::new(GatedTransport {
            entered: entered_tx,
            release: std::sync::Mutex::new(Some(release_rx)),
        }),
        GatedHandle {
            entered_rx,
            release_tx: Some(release_tx),
        },
    )
}

#[async_trait::async_trait]
impl SmtpTransport for GatedTransport {
    async fn send(&self, _msg: OutboundEmail) -> Result<(), TransportError> {
        let _ = self.entered.send(());
        // Take the receiver so the guard is never held across the await.
        let rx = { self.release.lock().unwrap().take() };
        if let Some(rx) = rx {
            let _ = rx.await; // dropped sender → proceed rather than hang
        }
        Ok(())
    }
}

// ── 06-01/06-02: admin session helpers, centralized here so every admin
// test crate (admin_auth, dashboard_crud, …) shares one implementation ──

use argon2::{Argon2, PasswordHasher};
use axum::http::HeaderMap;
use bookie::secrets::SecretString;

/// Password whose argon2id PHC `admin_cfg` bakes into the test config.
pub const ADMIN_PASSWORD: &str = "correct horse battery staple";

/// Username `admin_cfg` bakes into the test config (username+password lot:
/// admin login is disabled — fail closed — while the username is blank).
pub const ADMIN_USERNAME: &str = "host";

/// Test config whose `[admin].username` + `password_hash` are a real
/// credential pair (same construction as the 06-01 acceptance tests).
pub fn admin_cfg(password: &str) -> RuntimeConfig {
    let mut fc = test_file_config();
    let phc = Argon2::default()
        .hash_password(password.as_bytes())
        .expect("argon2id hash")
        .to_string();
    fc.admin.username = ADMIN_USERNAME.into();
    fc.admin.password_hash = SecretString::new(phc);
    resolve(fc).expect("admin test config resolves")
}

pub struct AdminResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

/// Drive the production router with an optional form body + Cookie header.
pub async fn admin_request(
    app: &Router,
    method: &str,
    uri: &str,
    form: Option<&str>,
    cookie: Option<&str>,
) -> AdminResponse {
    let mut builder = Request::builder().method(method).uri(uri);
    if form.is_some() {
        builder = builder.header("content-type", "application/x-www-form-urlencoded");
    }
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    let body = form.map_or_else(Body::empty, |value| Body::from(value.to_string()));
    let response = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    AdminResponse {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// Extract the `bookie_admin` + `bookie_csrf` cookie pair from a login
/// response, asserting both cookies are issued.
pub fn session_cookie(headers: &HeaderMap) -> String {
    let values: Vec<String> = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter(|value| value.starts_with("bookie_admin=") || value.starts_with("bookie_csrf="))
        .map(|value| value.split(';').next().unwrap().to_string())
        .collect();
    assert_eq!(values.len(), 2, "session and CSRF cookies must be issued");
    values.join("; ")
}

pub async fn admin_login(app: &Router, password: &str) -> AdminResponse {
    admin_request(
        app,
        "POST",
        "/admin/login",
        Some(&format!("username={ADMIN_USERNAME}&password={password}")),
        None,
    )
    .await
}

/// Log in and return (session cookie, CSRF token) for authenticated posts.
pub async fn admin_session(app: &Router, password: &str) -> (String, String) {
    let login = admin_login(app, password).await;
    assert_eq!(login.status, StatusCode::SEE_OTHER);
    let cookie = session_cookie(&login.headers);
    let page = admin_request(app, "GET", "/admin", None, Some(&cookie)).await;
    assert_eq!(page.status, StatusCode::OK);
    let csrf = page
        .body
        .split("name=\"csrf\" value=\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .expect("dashboard CSRF field")
        .to_string();
    (cookie, csrf)
}
