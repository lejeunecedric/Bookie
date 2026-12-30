//! Phase 8 task 08-05: authenticated SMTP administration integration tests.
//!
//! The real admin router, SQLite store, crypto and manager are used. All
//! transports and credentials are local synthetic fakes; no network or real
//! key is needed. Every test holds ENV_LOCK because even no-auth routes can
//! read process-global key provisioning on a blank-password path.

mod common;

use std::ffi::OsString;
use std::fmt::Write as _;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use ::config::{Map, Value, ValueKind};
use axum::Router;
use axum::http::StatusCode;
use bookie::calendar::NoopProvider;
use bookie::calendar::writer::NoopWriter;
use bookie::config::{FileConfig, LegacySmtpConfig, RuntimeConfig, ServerSection, resolve};
use bookie::crypto::{SMTP_KEY_FILE_ENV, SmtpKey};
use bookie::db::{Store, models, smtp};
use bookie::email::drain::DrainGate;
use bookie::email::manager::{ManagerSnapshot, SmtpManager};
use bookie::email::settings::SmtpSettings;
use bookie::email::transport::{
    FailurePhase, OutboundEmail, SmtpTransport, SmtpTransportFactory, TransportError,
    TransportFailure,
};
use bookie::http::AppState;
use bookie::http::admin::smtp::SmtpAdminState;
use bookie::http::middleware::{RateState, locale};
use bookie::i18n::Locale;
use bookie::secrets::SecretString;
use common::{ADMIN_PASSWORD, AdminResponse, admin_cfg, admin_request, admin_session, fixed_now};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

const ANTI_DEADLOCK: Duration = Duration::from_secs(10);
const OLD_SECRET: &str = "synthetic-admin-old-password-08-05-a101";
const NEW_SECRET: &str = "synthetic-admin-new-password-08-05-b202";
const VALIDATION_SECRET: &str = "synthetic-admin-validation-password-08-05-c303";
const RACE_SECRET: &str = "synthetic-admin-race-password-08-05-d404";
const ROLLBACK_SECRET: &str = "synthetic-admin-rollback-password-08-05-e505";
const RELOAD_LEGACY_SECRET: &str = "synthetic-admin-reload-legacy-08-05-f606";
const SCAN_OLD_SECRET: &str = "synthetic-admin-scan-old-08-05-a707";
const SCAN_NEW_SECRET: &str = "synthetic-admin-scan-new-08-05-b808";
const SCAN_FAILED_SECRET: &str = "synthetic-admin-scan-failed-08-05-c909";
const TRIGGER_DETAIL: &str = "synthetic-admin-smtp-trigger-08-05-d110";

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const LEGACY_ENV_KEYS: [&str; 6] = [
    "BOOKIE__SMTP__HOST",
    "BOOKIE__SMTP__PORT",
    "BOOKIE__SMTP__USERNAME",
    "BOOKIE__SMTP__PASSWORD",
    "BOOKIE__SMTP__FROM",
    "BOOKIE__SMTP__ALLOW_PRIVATE",
];

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "bookie-admin-smtp-{}-{}-{}",
            tag,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct EnvGuard {
    smtp_key: Option<OsString>,
    credentials: Option<OsString>,
    legacy: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn isolated() -> Self {
        let guard = Self {
            smtp_key: std::env::var_os(SMTP_KEY_FILE_ENV),
            credentials: std::env::var_os("CREDENTIALS_DIRECTORY"),
            legacy: LEGACY_ENV_KEYS
                .iter()
                .map(|key| (*key, std::env::var_os(*key)))
                .collect(),
        };
        // SAFETY: every test in this binary holds ENV_LOCK before constructing
        // its fixture, and the captured process state is restored on drop.
        unsafe {
            std::env::remove_var(SMTP_KEY_FILE_ENV);
            std::env::remove_var("CREDENTIALS_DIRECTORY");
            for key in LEGACY_ENV_KEYS {
                std::env::remove_var(key);
            }
        }
        guard
    }

    fn use_key(&self, path: &Path) {
        // SAFETY: serialized by ENV_LOCK for the full fixture lifetime.
        unsafe { std::env::set_var(SMTP_KEY_FILE_ENV, path.as_os_str()) };
    }

    fn clear_key(&self) {
        // SAFETY: serialized by ENV_LOCK for the full fixture lifetime.
        unsafe { std::env::remove_var(SMTP_KEY_FILE_ENV) };
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: ENV_LOCK is still held because it is declared after this
        // guard in Fixture and therefore drops after the environment restore.
        unsafe {
            match &self.smtp_key {
                Some(value) => std::env::set_var(SMTP_KEY_FILE_ENV, value),
                None => std::env::remove_var(SMTP_KEY_FILE_ENV),
            }
            match &self.credentials {
                Some(value) => std::env::set_var("CREDENTIALS_DIRECTORY", value),
                None => std::env::remove_var("CREDENTIALS_DIRECTORY"),
            }
            for (key, value) in &self.legacy {
                match value {
                    Some(value) => std::env::set_var(*key, value),
                    None => std::env::remove_var(*key),
                }
            }
        }
    }
}

fn smtp_key(byte: u8) -> SmtpKey {
    SmtpKey::from_bytes([byte; 32])
}

fn write_key(dir: &TestDir, name: &str, byte: u8) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("{}\n", format!("{byte:02x}").repeat(32))).unwrap();
    path
}

#[derive(Clone)]
enum FakeOutcome {
    Success,
    Error(TransportError),
    DetailedError(TransportFailure),
    Gated(Arc<SendGate>),
}

#[derive(Default)]
struct SendGate {
    entered: Notify,
    release: Notify,
    open: AtomicBool,
}

impl SendGate {
    fn release(&self) {
        self.open.store(true, Ordering::SeqCst);
        self.release.notify_waiters();
        // Also leave a permit for a waiter racing with the atomic store.
        self.release.notify_one();
    }
}

#[derive(Default)]
struct SharedConcurrency {
    active: AtomicUsize,
    max_active: AtomicUsize,
}

struct ActiveGuard(Arc<SharedConcurrency>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct Attempt {
    generation: usize,
    host: String,
    port: u16,
    sender: String,
    message: OutboundEmail,
}

struct FakeTransport {
    generation: usize,
    settings: SmtpSettings,
    outcome: FakeOutcome,
    concurrency: Arc<SharedConcurrency>,
    attempts: Mutex<Vec<Attempt>>,
}

impl FakeTransport {
    fn new(
        generation: usize,
        settings: SmtpSettings,
        outcome: FakeOutcome,
        concurrency: Arc<SharedConcurrency>,
    ) -> Self {
        Self {
            generation,
            settings,
            outcome,
            concurrency,
            attempts: Mutex::new(Vec::new()),
        }
    }

    fn attempts(&self) -> Vec<Attempt> {
        self.attempts.lock().unwrap().clone()
    }

    fn attempt_count(&self) -> usize {
        self.attempts.lock().unwrap().len()
    }

    async fn run(&self, msg: OutboundEmail) -> Result<(), TransportFailure> {
        let active = self.concurrency.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.concurrency
            .max_active
            .fetch_max(active, Ordering::SeqCst);
        let _active = ActiveGuard(Arc::clone(&self.concurrency));

        // Record entry before failure or blocking. No std mutex crosses await.
        self.attempts.lock().unwrap().push(Attempt {
            generation: self.generation,
            host: self.settings.host().to_string(),
            port: self.settings.port(),
            sender: self.settings.sender().to_string(),
            message: msg,
        });

        match &self.outcome {
            FakeOutcome::Success => Ok(()),
            FakeOutcome::Error(error) => Err(TransportFailure::from(*error)),
            FakeOutcome::DetailedError(failure) => Err(failure.clone()),
            FakeOutcome::Gated(gate) => {
                gate.entered.notify_one();
                if !gate.open.load(Ordering::SeqCst) {
                    gate.release.notified().await;
                }
                Ok(())
            }
        }
    }
}

#[async_trait::async_trait]
impl SmtpTransport for FakeTransport {
    async fn send(&self, msg: OutboundEmail) -> Result<(), TransportError> {
        FakeTransport::run(self, msg)
            .await
            .map_err(|failure| failure.class())
    }

    async fn send_detailed(&self, msg: OutboundEmail) -> Result<(), TransportFailure> {
        FakeTransport::run(self, msg).await
    }
}

#[derive(Clone)]
struct CapturedBuild {
    settings: SmtpSettings,
    deadline: Duration,
}

struct FakeFactory {
    builds: AtomicUsize,
    outcomes: Vec<FakeOutcome>,
    captured: Mutex<Vec<CapturedBuild>>,
    transports: Mutex<Vec<Arc<FakeTransport>>>,
    concurrency: Arc<SharedConcurrency>,
}

impl FakeFactory {
    fn new(outcomes: Vec<FakeOutcome>) -> Self {
        Self {
            builds: AtomicUsize::new(0),
            outcomes,
            captured: Mutex::new(Vec::new()),
            transports: Mutex::new(Vec::new()),
            concurrency: Arc::new(SharedConcurrency::default()),
        }
    }

    fn build_count(&self) -> usize {
        self.builds.load(Ordering::SeqCst)
    }

    fn captured(&self) -> Vec<CapturedBuild> {
        self.captured.lock().unwrap().clone()
    }

    fn transport(&self, generation: usize) -> Arc<FakeTransport> {
        self.transports.lock().unwrap()[generation - 1].clone()
    }

    fn attempt_count(&self) -> usize {
        self.transports
            .lock()
            .unwrap()
            .iter()
            .map(|transport| transport.attempt_count())
            .sum()
    }

    fn max_active(&self) -> usize {
        self.concurrency.max_active.load(Ordering::SeqCst)
    }

    fn active(&self) -> usize {
        self.concurrency.active.load(Ordering::SeqCst)
    }
}

impl SmtpTransportFactory for FakeFactory {
    fn build(&self, settings: &SmtpSettings, deadline: Duration) -> Arc<dyn SmtpTransport> {
        let generation = self.builds.fetch_add(1, Ordering::SeqCst) + 1;
        let outcome = self
            .outcomes
            .get(generation - 1)
            .cloned()
            .unwrap_or(FakeOutcome::Success);
        self.captured.lock().unwrap().push(CapturedBuild {
            settings: settings.clone(),
            deadline,
        });
        let transport = Arc::new(FakeTransport::new(
            generation,
            settings.clone(),
            outcome,
            Arc::clone(&self.concurrency),
        ));
        self.transports.lock().unwrap().push(Arc::clone(&transport));
        transport
    }
}

struct FixtureOptions {
    initial_key: Option<SmtpKey>,
    key_byte: Option<u8>,
    deadline: Duration,
    outcomes: Vec<FakeOutcome>,
}

impl Default for FixtureOptions {
    fn default() -> Self {
        Self {
            initial_key: None,
            key_byte: None,
            deadline: Duration::from_secs(2),
            outcomes: Vec::new(),
        }
    }
}

struct Fixture {
    app: Router,
    store: Arc<Store>,
    manager: Arc<SmtpManager>,
    factory: Arc<FakeFactory>,
    old_mail: Arc<FakeTransport>,
    smtp_admin: Arc<SmtpAdminState>,
    public_rate: Arc<RateState>,
    login_rate: Arc<RateState>,
    cookie: String,
    csrf: String,
    dir: TestDir,
    db_path: Option<PathBuf>,
    env: EnvGuard,
    // Declaration order is load-bearing: env restores before this lock drops.
    _env_lock: tokio::sync::MutexGuard<'static, ()>,
}

impl Fixture {
    async fn memory(initial: Option<SmtpSettings>) -> Self {
        Self::build(initial, false, FixtureOptions::default()).await
    }

    async fn memory_with(initial: Option<SmtpSettings>, options: FixtureOptions) -> Self {
        Self::build(initial, false, options).await
    }

    async fn file_with(initial: Option<SmtpSettings>, options: FixtureOptions) -> Self {
        Self::build(initial, true, options).await
    }

    async fn build(initial: Option<SmtpSettings>, file: bool, options: FixtureOptions) -> Self {
        let env_lock = ENV_LOCK.lock().await;
        let env = EnvGuard::isolated();
        let dir = TestDir::new(if file { "file" } else { "memory" });
        let db_path = file.then(|| dir.join("bookie.db"));
        let FixtureOptions {
            initial_key,
            key_byte,
            deadline,
            outcomes,
        } = options;
        if let Some(byte) = key_byte {
            let path = write_key(&dir, "smtp.key", byte);
            env.use_key(&path);
        }

        let store = match &db_path {
            Some(path) => Store::connect(path).await.expect("file store"),
            None => Store::connect_memory().await.expect("memory store"),
        };
        if let Some(settings) = &initial {
            smtp::save_with_key(store.pool(), settings, initial_key.as_ref())
                .await
                .expect("seed initial SMTP row");
            models::meta_set(
                store.pool(),
                smtp::SMTP_IMPORT_STATUS_KEY,
                smtp::SMTP_STATUS_EXISTING,
            )
            .await
            .expect("seed import history");
        }

        let cfg = admin_cfg(ADMIN_PASSWORD);
        let store = Arc::new(store);
        let old_mail = Arc::new(FakeTransport::new(
            0,
            initial.clone().unwrap_or_else(old_no_auth),
            FakeOutcome::Success,
            Arc::new(SharedConcurrency::default()),
        ));
        let factory = Arc::new(FakeFactory::new(outcomes));
        let snapshot = match &initial {
            Some(settings) => ManagerSnapshot::with_transport(settings.clone(), old_mail.clone()),
            None => ManagerSnapshot::unconfigured(),
        };
        let manager = Arc::new(SmtpManager::with_transport_factory(
            snapshot,
            factory.clone(),
        ));
        let smtp_admin = Arc::new(SmtpAdminState {
            rate: RateState::default(),
            test_deadline: deadline,
        });
        let public_rate = Arc::new(RateState::default());
        let login_rate = Arc::new(RateState::default());
        let state = AppState {
            store: Arc::clone(&store),
            cfg: Arc::new(cfg),
            calendar: Arc::new(NoopProvider),
            clock: fixed_now,
            rate: Arc::clone(&public_rate),
            login_rate: Arc::clone(&login_rate),
            smtp_manager: Arc::clone(&manager),
            smtp_admin: Arc::clone(&smtp_admin),
            calendar_writer: Arc::new(NoopWriter),
            drain_gate: Arc::new(DrainGate::new()),
        };

        // Omit the public outer limiter to pin the dedicated SMTP bucket and
        // prove the public/login maps are untouched by these requests.
        let app = bookie::http::admin::router(state.clone())
            .layer(axum::middleware::from_fn(locale))
            .with_state(state);
        let (cookie, csrf) = admin_session(&app, ADMIN_PASSWORD).await;
        Self {
            app,
            store,
            manager,
            factory,
            old_mail,
            smtp_admin,
            public_rate,
            login_rate,
            cookie,
            csrf,
            dir,
            db_path,
            env,
            _env_lock: env_lock,
        }
    }

    async fn get(&self, uri: &str) -> AdminResponse {
        admin_request(&self.app, "GET", uri, None, Some(&self.cookie)).await
    }

    async fn post(&self, path: &str, form: &str) -> AdminResponse {
        admin_request(&self.app, "POST", path, Some(form), Some(&self.cookie)).await
    }

    async fn test_save(&self, candidate: &Candidate) -> AdminResponse {
        self.post("/admin/smtp/test-save", &candidate.form(&self.csrf))
            .await
    }

    fn db_path(&self) -> &Path {
        self.db_path.as_deref().expect("file-backed fixture")
    }

    async fn close_store(&self) {
        self.store.pool().close().await;
    }

    async fn wait_for_rate_count(&self, expected: u32) {
        tokio::time::timeout(ANTI_DEADLOCK, async {
            loop {
                if smtp_rate_count(&self.smtp_admin) >= expected {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("requests did not reach the SMTP limiter");
    }
}

#[derive(Clone)]
struct Candidate {
    host: String,
    port: String,
    sender: String,
    username: String,
    password: String,
    allow_private: bool,
}

impl Candidate {
    fn new(host: &str, sender: &str) -> Self {
        Self {
            host: host.to_string(),
            port: "587".to_string(),
            sender: sender.to_string(),
            username: String::new(),
            password: String::new(),
            allow_private: false,
        }
    }

    fn port(mut self, port: &str) -> Self {
        self.port = port.to_string();
        self
    }

    fn username(mut self, username: &str) -> Self {
        self.username = username.to_string();
        self
    }

    fn password(mut self, password: &str) -> Self {
        self.password = password.to_string();
        self
    }

    fn allow_private(mut self, allow: bool) -> Self {
        self.allow_private = allow;
        self
    }

    fn form(&self, csrf: &str) -> String {
        self.form_with_csrf(Some(csrf))
    }

    fn form_with_csrf(&self, csrf: Option<&str>) -> String {
        let mut fields = Vec::new();
        if let Some(csrf) = csrf {
            fields.push(("csrf", csrf));
        }
        fields.extend([
            ("host", self.host.as_str()),
            ("port", self.port.as_str()),
            ("sender", self.sender.as_str()),
            ("username", self.username.as_str()),
            ("password", self.password.as_str()),
        ]);
        if self.allow_private {
            fields.push(("allow_private", "1"));
        }
        encode_form(&fields)
    }
}

fn encode_component(output: &mut String, value: &str) {
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                output.push(char::from(byte));
            }
            b' ' => output.push('+'),
            _ => write!(output, "%{byte:02X}").expect("write form escape into String"),
        }
    }
}

fn encode_form(fields: &[(&str, &str)]) -> String {
    let mut output = String::new();
    for (index, (key, value)) in fields.iter().enumerate() {
        if index != 0 {
            output.push('&');
        }
        encode_component(&mut output, key);
        output.push('=');
        encode_component(&mut output, value);
    }
    output
}

fn clear_form(csrf: &str, confirm: &str) -> String {
    encode_form(&[("csrf", csrf), ("confirm", confirm)])
}

fn smtp_settings(
    host: &str,
    port: u16,
    sender: &str,
    username: Option<&str>,
    password: Option<&str>,
    allow_private: bool,
    verified: bool,
) -> SmtpSettings {
    SmtpSettings::new(
        host.to_string(),
        port,
        sender.to_string(),
        username.map(str::to_string),
        password.map(|value| SecretString::new(value.to_string())),
        allow_private,
        verified,
    )
    .expect("valid synthetic SMTP settings")
}

fn old_no_auth() -> SmtpSettings {
    smtp_settings(
        "old.example.com",
        2525,
        "old@example.com",
        None,
        None,
        true,
        true,
    )
}

fn old_auth(password: &str) -> SmtpSettings {
    smtp_settings(
        "old.example.com",
        2525,
        "old@example.com",
        Some("old-user"),
        Some(password),
        true,
        true,
    )
}

fn probe() -> OutboundEmail {
    OutboundEmail {
        to: "probe@example.com".to_string(),
        cc: None,
        subject: "synthetic probe".to_string(),
        text: "synthetic probe".to_string(),
        html: "<p>synthetic probe</p>".to_string(),
        attachment: None,
    }
}

// Whole-value comparisons intentionally have no Debug output: password_bytes
// is ciphertext and must never be printed by a failing assertion.
#[allow(dead_code)]
#[derive(Clone, PartialEq, Eq, sqlx::FromRow)]
struct StoredRow {
    host: String,
    port: i64,
    sender: String,
    username: Option<String>,
    password_bytes: Option<Vec<u8>>,
    allow_private: bool,
    delivery_verified: bool,
    updated_at: String,
}

async fn stored_row(store: &Store) -> Option<StoredRow> {
    sqlx::query_as::<_, StoredRow>(
        "SELECT host, port, sender, username, password_bytes, allow_private, \
         delivery_verified, updated_at FROM smtp_settings WHERE id = 1",
    )
    .fetch_optional(store.pool())
    .await
    .unwrap()
}

async fn meta(store: &Store, key: &str) -> Option<String> {
    models::meta_get(store.pool(), key).await.unwrap()
}

async fn settings_count(store: &Store) -> i64 {
    sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM smtp_settings WHERE id = 1")
        .fetch_one(store.pool())
        .await
        .unwrap()
        .0
}

#[allow(dead_code)] // every field participates in whole-row equality checks
#[derive(Clone, PartialEq, Eq)]
struct OutboxState {
    status: String,
    attempts: i64,
    next_retry_at: String,
    last_error: Option<String>,
    sent_at: Option<String>,
}

async fn seed_outbox(store: &Store) -> i64 {
    let (event_type_id,): (i64,) = sqlx::query_as(
        "INSERT INTO event_types (slug, title, duration_min, slot_increment_min) \
         VALUES ('smtp-admin-fixture', 'Fixture', 30, 15) RETURNING id",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    let (booking_id,): (i64,) = sqlx::query_as(
        "INSERT INTO bookings (\
            event_type_id, local_start, local_end, zone_id, utc_start, utc_end, \
            attendee_name, attendee_email\
         ) VALUES (
            ?, '2026-12-07T09:00:00', '2026-12-07T09:30:00', 'UTC', \
            '2026-12-07T09:00:00', '2026-12-07T09:30:00', \
            'Fixture', 'fixture@example.com'\
         ) RETURNING id",
    )
    .bind(event_type_id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    sqlx::query_as::<_, (i64,)>(
        "INSERT INTO email_outbox (booking_id, kind, next_retry_at) \
         VALUES (?, 'confirmation', '2000-01-01T00:00:00') RETURNING id",
    )
    .bind(booking_id)
    .fetch_one(store.pool())
    .await
    .unwrap()
    .0
}

async fn outbox_state(store: &Store, id: i64) -> OutboxState {
    let (status, attempts, next_retry_at, last_error, sent_at) =
        sqlx::query_as::<_, (String, i64, String, Option<String>, Option<String>)>(
            "SELECT status, attempts, next_retry_at, last_error, sent_at \
         FROM email_outbox WHERE id = ?",
        )
        .bind(id)
        .fetch_one(store.pool())
        .await
        .unwrap();
    OutboxState {
        status,
        attempts,
        next_retry_at,
        last_error,
        sent_at,
    }
}

fn assert_old_active(fixture: &Fixture, expected: &SmtpSettings) {
    let snapshot = fixture.manager.snapshot();
    let active = snapshot
        .settings()
        .expect("old snapshot remains configured");
    assert!(active == expected, "active SMTP settings changed");
    assert_eq!(snapshot.sender(), expected.sender());
    assert_eq!(
        snapshot.email_delivery_enabled(),
        expected.delivery_verified(),
        "runtime delivery gate changed"
    );
}

fn assert_redirect(response: &AdminResponse, location: &str) {
    assert_eq!(response.status, StatusCode::SEE_OTHER);
    assert_eq!(
        response
            .headers
            .get("location")
            .and_then(|value| value.to_str().ok()),
        Some(location)
    );
}

fn password_input(html: &str) -> &str {
    html.split("<input id=\"smtp-password\"")
        .nth(1)
        .and_then(|tail| tail.split('>').next())
        .expect("SMTP password input")
}

fn assert_html_lacks(html: &str, secrets: &[&str], row: Option<&StoredRow>) {
    for (index, secret) in secrets.iter().enumerate() {
        assert!(
            !html.contains(secret),
            "synthetic secret index {index} appeared in HTML"
        );
    }
    if let Some(blob) = row.and_then(|row| row.password_bytes.as_deref()) {
        assert!(
            !html.contains(&hex::encode(blob)),
            "hex ciphertext appeared in HTML"
        );
        let lossy = String::from_utf8_lossy(blob);
        assert!(
            lossy.is_empty() || !html.contains(lossy.as_ref()),
            "raw ciphertext appeared in HTML"
        );
    }
}

fn assert_db_and_wal_lack(db: &Path, secrets: &[&str]) {
    for suffix in ["", "-wal"] {
        let path = PathBuf::from(format!("{}{suffix}", db.display()));
        assert!(path.exists(), "missing DB/WAL fixture: {}", path.display());
        let bytes = std::fs::read(&path).unwrap();
        for (index, secret) in secrets.iter().enumerate() {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes()),
                "synthetic plaintext index {index} found in {}",
                path.display()
            );
        }
    }
}

fn rate_snapshot(rate: &RateState) -> std::collections::HashMap<String, (u32, u64)> {
    rate.map.lock().unwrap().clone()
}

fn smtp_rate_count(state: &SmtpAdminState) -> u32 {
    state
        .rate
        .map
        .lock()
        .unwrap()
        .values()
        .map(|(count, _)| *count)
        .sum()
}

fn spawn_post(
    app: Router,
    cookie: String,
    path: &'static str,
    form: String,
) -> JoinHandle<AdminResponse> {
    tokio::spawn(async move { admin_request(&app, "POST", path, Some(&form), Some(&cookie)).await })
}

struct PollHandle {
    polls: Arc<AtomicUsize>,
    polled: Arc<Notify>,
    finished: Arc<AtomicBool>,
}

impl PollHandle {
    fn polls(&self) -> usize {
        self.polls.load(Ordering::SeqCst)
    }

    fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    async fn wait_for_poll(&self, expected: usize) {
        tokio::time::timeout(ANTI_DEADLOCK, async {
            loop {
                if self.polls() >= expected {
                    break;
                }
                self.polled.notified().await;
            }
        })
        .await
        .expect("request future was not polled");
    }
}

struct PollProbe<F: Future> {
    future: Pin<Box<F>>,
    polls: Arc<AtomicUsize>,
    polled: Arc<Notify>,
    finished: Arc<AtomicBool>,
}

// Moving the wrapper moves only the pointer to the independently pinned future.
impl<F: Future> Unpin for PollProbe<F> {}

impl<F: Future> PollProbe<F> {
    fn new(future: F) -> (Self, PollHandle) {
        let polls = Arc::new(AtomicUsize::new(0));
        let polled = Arc::new(Notify::new());
        let finished = Arc::new(AtomicBool::new(false));
        let handle = PollHandle {
            polls: Arc::clone(&polls),
            polled: Arc::clone(&polled),
            finished: Arc::clone(&finished),
        };
        let probe = Self {
            future: Box::pin(future),
            polls,
            polled,
            finished,
        };
        (probe, handle)
    }
}

impl<F: Future> Future for PollProbe<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let result = this.future.as_mut().poll(cx);
        // Notify only after a complete outer poll, so the checkpoint cannot
        // race ahead of the request code driven by that poll.
        this.polls.fetch_add(1, Ordering::SeqCst);
        if result.is_ready() {
            this.finished.store(true, Ordering::SeqCst);
        }
        this.polled.notify_one();
        result
    }
}

fn spawn_probed_post(
    app: Router,
    cookie: String,
    path: &'static str,
    form: String,
) -> (JoinHandle<AdminResponse>, PollHandle) {
    let request =
        async move { admin_request(&app, "POST", path, Some(&form), Some(&cookie)).await };
    let (probe, handle) = PollProbe::new(request);
    (tokio::spawn(probe), handle)
}

/// Poll the real mutex once with a no-op waker, then cancel the probe. Pending
/// proves that the mutex is unavailable now; Ready would acquire and release
/// it. This does not identify the owner or another request's queue position.
fn admin_lock_is_pending(manager: &SmtpManager) -> bool {
    let mut context = Context::from_waker(std::task::Waker::noop());
    let mut lock = std::pin::pin!(manager.admin_lock());
    match lock.as_mut().poll(&mut context) {
        Poll::Pending => true,
        Poll::Ready(guard) => {
            drop(guard);
            false
        }
    }
}

async fn data_version(connection: &mut sqlx::sqlite::SqliteConnection) -> i64 {
    sqlx::query_as::<_, (i64,)>("PRAGMA data_version")
        .fetch_one(connection)
        .await
        .unwrap()
        .0
}

async fn join_response(handle: JoinHandle<AdminResponse>) -> AdminResponse {
    match tokio::time::timeout(ANTI_DEADLOCK, handle).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => panic!("request task failed: {error}"),
        Err(_) => panic!("request task exceeded anti-deadlock guard"),
    }
}

async fn send_probe(snapshot: &ManagerSnapshot) {
    tokio::time::timeout(ANTI_DEADLOCK, snapshot.send(probe()))
        .await
        .expect("anti-deadlock guard around direct probe")
        .expect("synthetic probe send");
}

async fn wait_entered(gate: &SendGate) {
    tokio::time::timeout(ANTI_DEADLOCK, gate.entered.notified())
        .await
        .expect("fake send was not entered");
}

fn text(value: &str) -> ValueKind {
    ValueKind::String(value.to_string())
}

fn raw(kind: ValueKind) -> LegacySmtpConfig {
    LegacySmtpConfig::from(Value::new(None, kind))
}

fn legacy(entries: &[(&str, ValueKind)]) -> LegacySmtpConfig {
    let mut map: Map<String, Value> = Map::new();
    for (key, kind) in entries {
        map.insert((*key).to_string(), Value::new(None, kind.clone()));
    }
    raw(ValueKind::Table(map))
}

fn valid_legacy(host: &str, port: i64, sender: &str) -> LegacySmtpConfig {
    legacy(&[
        ("host", text(host)),
        ("port", ValueKind::I64(port)),
        ("from", text(sender)),
        ("allow_private", ValueKind::Boolean(true)),
    ])
}

type Booted = (Store, RuntimeConfig, Arc<SmtpManager>);

async fn boot_reload(db: &Path, legacy_smtp: LegacySmtpConfig) -> Booted {
    let file = FileConfig {
        server: ServerSection {
            db_path: db.to_string_lossy().into_owned(),
            ..Default::default()
        },
        ..Default::default()
    };
    let cfg = resolve(file).expect("reload config resolves");
    bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("reload boot succeeds")
}

enum ReloadExpected {
    Verified { host: String, sender: String },
    Unverified { host: String, sender: String },
    Unconfigured,
}

async fn assert_reload_cycle(fixture: &Fixture, expected: ReloadExpected) {
    let valid = valid_legacy("legacy-valid.example.com", 2626, "legacy-valid@example.com");
    let malformed = legacy(&[
        ("host", text("legacy-malformed.example.com")),
        ("port", ValueKind::Float(587.0)),
        ("from", text("legacy-malformed@example.com")),
        ("username", text("legacy-user")),
        ("password", text(RELOAD_LEGACY_SECRET)),
    ]);

    for legacy in [valid, malformed] {
        let (store, _cfg, manager) = boot_reload(fixture.db_path(), legacy).await;
        assert!(!Arc::ptr_eq(&fixture.manager, &manager));
        let snapshot = manager.snapshot();
        match &expected {
            ReloadExpected::Verified { host, sender } => {
                let settings = snapshot.settings().expect("verified reloaded settings");
                assert_eq!(settings.host(), host.as_str());
                assert_eq!(settings.sender(), sender.as_str());
                assert!(settings.delivery_verified());
                assert!(snapshot.email_delivery_enabled());
                assert_eq!(settings_count(&store).await, 1);
            }
            ReloadExpected::Unverified { host, sender } => {
                let settings = snapshot.settings().expect("unverified reloaded settings");
                assert_eq!(settings.host(), host.as_str());
                assert_eq!(settings.sender(), sender.as_str());
                assert_eq!(settings.username(), None);
                assert!(settings.password().is_none());
                assert!(!settings.delivery_verified());
                assert!(!snapshot.email_delivery_enabled());
                assert_eq!(settings_count(&store).await, 1);
            }
            ReloadExpected::Unconfigured => {
                assert!(!snapshot.is_configured());
                assert_eq!(snapshot.sender(), "");
                assert!(!snapshot.email_delivery_enabled());
                assert_eq!(settings_count(&store).await, 0);
            }
        }
        assert_eq!(
            meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
            Some("1")
        );
        assert_eq!(
            meta(&store, smtp::SMTP_IMPORT_STATUS_KEY).await.as_deref(),
            Some(smtp::SMTP_STATUS_EXISTING)
        );
        let runtime = match &expected {
            ReloadExpected::Verified { .. } => smtp::SMTP_RUNTIME_VERIFIED,
            ReloadExpected::Unverified { .. } => smtp::SMTP_RUNTIME_UNVERIFIED,
            ReloadExpected::Unconfigured => smtp::SMTP_RUNTIME_UNCONFIGURED,
        };
        assert_eq!(
            meta(&store, smtp::SMTP_RUNTIME_STATUS_KEY).await.as_deref(),
            Some(runtime)
        );
        assert_db_and_wal_lack(fixture.db_path(), &[RELOAD_LEGACY_SECRET]);
        drop(snapshot);
        drop(manager);
        store.pool().close().await;
    }
}

#[tokio::test]
async fn auth_csrf_confirmation_and_get_redaction_are_fail_closed() {
    let initial = old_auth(OLD_SECRET);
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            initial_key: Some(smtp_key(0x11)),
            ..Default::default()
        },
    )
    .await;
    let before = stored_row(&fixture.store).await;
    let marker_before = meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await;
    let import_before = meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await;
    let runtime_before = meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await;
    let candidate = Candidate::new("candidate.example.com", "candidate@example.com");

    let anonymous_get = admin_request(&fixture.app, "GET", "/admin/smtp", None, None).await;
    assert_redirect(&anonymous_get, "/admin/login");
    let anonymous_post = admin_request(
        &fixture.app,
        "POST",
        "/admin/smtp/test-save",
        Some(&candidate.form(&fixture.csrf)),
        None,
    )
    .await;
    assert_redirect(&anonymous_post, "/admin/login");
    for path in ["/admin/smtp/clear-auth", "/admin/smtp/clear"] {
        let anonymous_clear = admin_request(
            &fixture.app,
            "POST",
            path,
            Some(&clear_form(&fixture.csrf, "yes")),
            None,
        )
        .await;
        assert_redirect(&anonymous_clear, "/admin/login");
    }

    let missing = fixture
        .post("/admin/smtp/test-save", &candidate.form_with_csrf(None))
        .await;
    assert_eq!(missing.status, StatusCode::FORBIDDEN);
    let wrong = fixture
        .post("/admin/smtp/test-save", &candidate.form("wrong-csrf"))
        .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    let clear_missing = fixture
        .post("/admin/smtp/clear", &encode_form(&[("confirm", "yes")]))
        .await;
    assert_eq!(clear_missing.status, StatusCode::FORBIDDEN);
    let clear_wrong = fixture
        .post("/admin/smtp/clear", &clear_form("wrong-csrf", "yes"))
        .await;
    assert_eq!(clear_wrong.status, StatusCode::FORBIDDEN);
    let clear_auth_missing = fixture
        .post(
            "/admin/smtp/clear-auth",
            &encode_form(&[("confirm", "yes")]),
        )
        .await;
    assert_eq!(clear_auth_missing.status, StatusCode::FORBIDDEN);
    let clear_auth_wrong = fixture
        .post("/admin/smtp/clear-auth", &clear_form("wrong-csrf", "yes"))
        .await;
    assert_eq!(clear_auth_wrong.status, StatusCode::FORBIDDEN);
    for path in ["/admin/smtp/clear-auth", "/admin/smtp/clear"] {
        let unconfirmed = fixture.post(path, &clear_form(&fixture.csrf, "no")).await;
        assert_eq!(unconfirmed.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(
        smtp_rate_count(&fixture.smtp_admin),
        0,
        "auth/CSRF/confirmation failures consumed the test-save bucket"
    );

    assert!(stored_row(&fixture.store).await == before);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await,
        marker_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await,
        import_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await,
        runtime_before
    );
    assert_eq!(fixture.factory.build_count(), 0);
    assert_eq!(fixture.factory.attempt_count(), 0);
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    assert_old_active(&fixture, &initial);

    let page = fixture.get("/admin/smtp").await;
    assert_eq!(page.status, StatusCode::OK);
    for expected in [
        "old.example.com",
        "2525",
        "old@example.com",
        "old-user",
        Locale::En.admin_copy().smtp_status_import_existing,
        Locale::En.admin_copy().smtp_status_runtime_verified,
    ] {
        assert!(page.body.contains(expected), "GET omitted a public field");
    }
    let password = password_input(&page.body);
    assert!(password.contains("type=\"password\""));
    assert!(password.contains("name=\"password\""));
    assert!(!password.contains("value="), "password must be write-only");
    assert_html_lacks(&page.body, &[OLD_SECRET], before.as_ref());
}

#[tokio::test]
async fn invalid_candidates_are_sanitized_422_and_preserve_everything() {
    let initial = old_no_auth();
    let fixture = Fixture::memory(Some(initial.clone())).await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let marker_before = meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await;
    let import_before = meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await;
    let runtime_before = meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await;
    let cases = [
        Candidate::new("", "candidate@example.com"),
        Candidate::new("candidate.example.com", "candidate@example.com").port("65536"),
        Candidate::new("candidate.example.com", "Book <book@example.com>"),
        Candidate::new("candidate.example.com", "candidate@example.com").username("user-only"),
        Candidate::new("candidate.example.com", "candidate@example.com")
            .password(VALIDATION_SECRET),
    ];

    for candidate in &cases {
        let response = fixture.test_save(candidate).await;
        assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!response.body.contains("smtp transport:"));
        assert!(!response.body.contains("Book <book@example.com>"));
        assert_html_lacks(&response.body, &[VALIDATION_SECRET], before.as_ref());
        assert!(!password_input(&response.body).contains("value="));
        assert!(stored_row(&fixture.store).await == before);
        assert_old_active(&fixture, &initial);
        assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    }
    assert_eq!(fixture.factory.build_count(), 0);
    assert_eq!(fixture.factory.attempt_count(), 0);
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await,
        marker_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await,
        import_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await,
        runtime_before
    );
}

#[tokio::test]
async fn no_auth_success_persists_and_activates_the_exact_tested_transport() {
    let initial = old_no_auth();
    let fixture = Fixture::memory(Some(initial)).await;
    let candidate = Candidate::new("candidate.example.com", "candidate@example.com")
        .port("2626")
        .allow_private(true);
    let response = fixture.test_save(&candidate).await;
    assert_redirect(&response, "/admin/smtp?notice=test-save");

    assert_eq!(fixture.factory.build_count(), 1);
    assert_eq!(fixture.factory.attempt_count(), 1);
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    let candidate_mail = fixture.factory.transport(1);
    let attempts = candidate_mail.attempts();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].message.to, "candidate@example.com");
    assert_eq!(attempts[0].message.cc, None);
    assert_eq!(attempts[0].message.attachment, None);
    assert_eq!(
        attempts[0].message.subject,
        "Bookie SMTP configuration test"
    );

    let expected = smtp_settings(
        "candidate.example.com",
        2626,
        "candidate@example.com",
        None,
        None,
        true,
        true,
    );
    let row = stored_row(&fixture.store).await.unwrap();
    assert_eq!(row.host, expected.host());
    assert_eq!(row.port, i64::from(expected.port()));
    assert_eq!(row.sender, expected.sender());
    assert_eq!(row.username, None);
    assert!(row.password_bytes.is_none());
    assert!(row.allow_private);
    assert!(row.delivery_verified);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_MARKER)
            .await
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY)
            .await
            .as_deref(),
        Some(smtp::SMTP_RUNTIME_VERIFIED)
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY)
            .await
            .as_deref(),
        Some(smtp::SMTP_STATUS_EXISTING)
    );
    assert_old_active(&fixture, &expected);

    // The activated snapshot must use the same fake, without another build.
    send_probe(&fixture.manager.snapshot()).await;
    assert_eq!(fixture.factory.build_count(), 1);
    assert_eq!(candidate_mail.attempt_count(), 2);
    assert_eq!(candidate_mail.attempts()[1].message.to, "probe@example.com");
    assert_eq!(fixture.old_mail.attempt_count(), 0);
}

#[tokio::test]
async fn connect_server_and_build_failures_preserve_db_ram_and_outbox() {
    let initial = old_no_auth();
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            outcomes: vec![
                FakeOutcome::Error(TransportError::Connect),
                FakeOutcome::Error(TransportError::Server),
                FakeOutcome::Error(TransportError::Build),
            ],
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let runtime_before = meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await;
    let cases = [
        (
            "connect.example.com",
            "connect@example.com",
            StatusCode::BAD_GATEWAY,
        ),
        (
            "server.example.com",
            "server@example.com",
            StatusCode::BAD_GATEWAY,
        ),
        (
            "build.example.com",
            "build@example.com",
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ];

    for (index, (host, sender, status)) in cases.into_iter().enumerate() {
        let response = fixture.test_save(&Candidate::new(host, sender)).await;
        assert_eq!(response.status, status);
        assert!(!response.body.contains("smtp transport:"));
        assert_eq!(fixture.factory.build_count(), index + 1);
        assert_eq!(fixture.factory.attempt_count(), index + 1);
        assert_eq!(fixture.factory.transport(index + 1).attempt_count(), 1);
        assert!(stored_row(&fixture.store).await == before);
        assert_old_active(&fixture, &initial);
        assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
        assert_eq!(
            meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await,
            runtime_before
        );
    }
    tokio::task::yield_now().await;
    assert_eq!(
        fixture.factory.build_count(),
        3,
        "failure triggered a retry"
    );
    assert_eq!(
        fixture.factory.attempt_count(),
        3,
        "failure triggered a retry"
    );
    assert_eq!(fixture.old_mail.attempt_count(), 0);
}

#[tokio::test]
async fn non_timeout_disconnect_after_data_warns_outcome_unknown_without_retry() {
    let initial = old_no_auth();
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            outcomes: vec![FakeOutcome::DetailedError(TransportFailure::from_parts(
                TransportError::Connect,
                FailurePhase::Unknown,
                true,
                None,
            ))],
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let marker_before = meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await;
    let import_before = meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await;
    let runtime_before = meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await;

    let response = fixture
        .test_save(&Candidate::new(
            "disconnect.example.com",
            "disconnect@example.com",
        ))
        .await;
    assert_eq!(response.status, StatusCode::BAD_GATEWAY);
    let t = Locale::En.admin_copy();
    assert!(response.body.contains(t.smtp_error_outcome_unknown));
    assert!(!response.body.contains(t.smtp_error_connect));
    assert!(!response.body.contains("smtp transport:"));
    assert!(stored_row(&fixture.store).await == before);
    assert_old_active(&fixture, &initial);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await,
        marker_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await,
        import_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await,
        runtime_before
    );
    assert_eq!(fixture.factory.build_count(), 1);
    assert_eq!(fixture.factory.attempt_count(), 1);
    assert_eq!(fixture.old_mail.attempt_count(), 0);

    tokio::task::yield_now().await;
    assert_eq!(
        fixture.factory.build_count(),
        1,
        "failure triggered a retry"
    );
    assert_eq!(
        fixture.factory.attempt_count(),
        1,
        "failure triggered a retry"
    );

    // The previous RAM transport remains the exact usable snapshot; this
    // explicit probe is not a candidate retry.
    send_probe(&fixture.manager.snapshot()).await;
    assert_eq!(fixture.old_mail.attempt_count(), 1);
    assert_eq!(fixture.factory.attempt_count(), 1);
}

#[tokio::test]
async fn detailed_dns_policy_and_starttls_failures_use_dedicated_copies() {
    let initial = old_no_auth();
    let detailed = |phase| {
        FakeOutcome::DetailedError(TransportFailure::from_parts(
            TransportError::Connect,
            phase,
            false,
            None,
        ))
    };
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            outcomes: vec![
                detailed(FailurePhase::Dns),
                detailed(FailurePhase::Policy),
                detailed(FailurePhase::Policy),
                detailed(FailurePhase::StartTls),
            ],
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let runtime_before = meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await;
    let t = Locale::En.admin_copy();
    let cases = [
        (
            Candidate::new("dns.example.com", "dns@example.com"),
            t.smtp_error_dns,
        ),
        (
            Candidate::new("private.example.com", "private@example.com"),
            t.smtp_error_policy_private,
        ),
        (
            Candidate::new("blocked.example.com", "blocked@example.com").allow_private(true),
            t.smtp_error_policy_blocked,
        ),
        (
            Candidate::new("starttls.example.com", "starttls@example.com"),
            t.smtp_error_start_tls,
        ),
    ];

    for (index, (candidate, expected_copy)) in cases.into_iter().enumerate() {
        let response = fixture.test_save(&candidate).await;
        assert_eq!(response.status, StatusCode::BAD_GATEWAY);
        assert!(response.body.contains(expected_copy));
        assert!(!response.body.contains(t.smtp_error_outcome_unknown));
        assert!(!response.body.contains("smtp transport:"));
        assert_eq!(fixture.factory.build_count(), index + 1);
        assert_eq!(fixture.factory.attempt_count(), index + 1);
        assert_eq!(fixture.factory.transport(index + 1).attempt_count(), 1);
        assert!(stored_row(&fixture.store).await == before);
        assert_old_active(&fixture, &initial);
        assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
        assert_eq!(
            meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await,
            runtime_before
        );
    }

    tokio::task::yield_now().await;
    assert_eq!(
        fixture.factory.build_count(),
        4,
        "failure triggered a retry"
    );
    assert_eq!(
        fixture.factory.attempt_count(),
        4,
        "failure triggered a retry"
    );
    assert_eq!(fixture.old_mail.attempt_count(), 0);
}

#[tokio::test]
async fn candidate_timeout_uses_the_short_injected_deadline_without_retry() {
    let initial = old_no_auth();
    let gate = Arc::new(SendGate::default());
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            deadline: Duration::from_millis(40),
            outcomes: vec![FakeOutcome::Gated(Arc::clone(&gate))],
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let runtime_before = meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await;

    let started = Instant::now();
    let response = tokio::time::timeout(
        Duration::from_secs(5),
        fixture.test_save(&Candidate::new("slow.example.com", "slow@example.com")),
    )
    .await
    .expect("anti-deadlock guard around candidate timeout");
    assert_eq!(response.status, StatusCode::BAD_GATEWAY);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "candidate used the production 30 s deadline"
    );
    assert_eq!(
        fixture.factory.captured()[0].deadline,
        Duration::from_millis(40)
    );
    assert_eq!(fixture.factory.build_count(), 1);
    assert_eq!(fixture.factory.attempt_count(), 1);
    assert_eq!(fixture.factory.active(), 0, "cancelled send stayed active");
    assert!(stored_row(&fixture.store).await == before);
    assert_old_active(&fixture, &initial);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await,
        runtime_before
    );
    let t = Locale::En.admin_copy();
    assert!(response.body.contains(t.smtp_error_timeout));
    assert!(!response.body.contains(t.smtp_error_outcome_unknown));
    assert!(!response.body.contains("smtp transport:"));
    gate.release();
    tokio::task::yield_now().await;
    assert_eq!(
        fixture.factory.attempt_count(),
        1,
        "timeout triggered a retry"
    );
}

#[tokio::test]
async fn blank_password_preserves_the_old_secret_and_never_implicitly_clears_auth() {
    let initial = old_auth(OLD_SECRET);
    let key = smtp_key(0x31);
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            initial_key: Some(key.clone()),
            key_byte: Some(0x31),
            ..Default::default()
        },
    )
    .await;
    let loaded = smtp::load_with_key(fixture.store.pool(), Some(&key))
        .await
        .unwrap()
        .unwrap();
    assert!(
        loaded.password().map(SecretString::expose) == Some(OLD_SECRET),
        "initial synthetic ciphertext did not round-trip"
    );
    let before = stored_row(&fixture.store).await;
    assert!(
        before
            .as_ref()
            .and_then(|row| row.password_bytes.as_deref())
            .is_some_and(|blob| blob.starts_with(bookie::crypto::MAGIC))
    );

    let blank_username = Candidate::new("new.example.com", "new@example.com");
    let rejected = fixture.test_save(&blank_username).await;
    assert_eq!(rejected.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(fixture.factory.build_count(), 0);
    assert!(stored_row(&fixture.store).await == before);
    assert_old_active(&fixture, &initial);
    assert_html_lacks(&rejected.body, &[OLD_SECRET], before.as_ref());

    let candidate = Candidate::new("new.example.com", "new@example.com")
        .port("2627")
        .username("new-user")
        .allow_private(true);
    let response = fixture.test_save(&candidate).await;
    assert_redirect(&response, "/admin/smtp?notice=test-save");
    assert_eq!(fixture.factory.build_count(), 1);
    let captured = fixture.factory.captured();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].settings.host(), "new.example.com");
    assert_eq!(captured[0].settings.port(), 2627);
    assert_eq!(captured[0].settings.sender(), "new@example.com");
    assert_eq!(captured[0].settings.username(), Some("new-user"));
    assert!(
        captured[0].settings.password().map(SecretString::expose) == Some(OLD_SECRET),
        "factory did not receive the preserved plaintext"
    );
    let candidate_mail = fixture.factory.transport(1);
    assert_eq!(candidate_mail.attempt_count(), 1);
    assert_eq!(
        candidate_mail.attempts()[0].message.to,
        "new@example.com",
        "auto-test must use the new FROM"
    );

    let expected = smtp_settings(
        "new.example.com",
        2627,
        "new@example.com",
        Some("new-user"),
        Some(OLD_SECRET),
        true,
        true,
    );
    let loaded = smtp::load_with_key(fixture.store.pool(), Some(&key))
        .await
        .unwrap()
        .unwrap();
    assert!(
        loaded == expected,
        "saved settings did not preserve the secret"
    );
    assert_old_active(&fixture, &expected);
    let row = stored_row(&fixture.store).await;
    let page = fixture.get("/admin/smtp").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!password_input(&page.body).contains("value="));
    assert_html_lacks(&page.body, &[OLD_SECRET], row.as_ref());
    assert_eq!(fixture.old_mail.attempt_count(), 0);
}

#[tokio::test]
async fn wrong_key_blank_fails_but_nonblank_rotation_and_clears_recover() {
    let initial = old_auth(OLD_SECRET);
    let old_key = smtp_key(0x61);
    let new_key = smtp_key(0x62);
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            initial_key: Some(old_key.clone()),
            key_byte: Some(0x62),
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let marker_before = meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await;
    let import_before = meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await;

    let blank = Candidate::new("blank.example.com", "blank@example.com").username("new-user");
    let rejected = fixture.test_save(&blank).await;
    assert_eq!(rejected.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(fixture.factory.build_count(), 0);
    assert_eq!(fixture.factory.attempt_count(), 0);
    assert!(stored_row(&fixture.store).await == before);
    assert_old_active(&fixture, &initial);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    assert_html_lacks(&rejected.body, &[OLD_SECRET, NEW_SECRET], before.as_ref());
    // Only sanitized runtime health changes on this load failure; settings,
    // marker, import history, RAM and outbox remain untouched.
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY)
            .await
            .as_deref(),
        Some(smtp::SMTP_RUNTIME_KEY_ERROR)
    );

    // A new ciphertext is prepared before the candidate send: even a nonblank
    // replacement cannot reach the factory while no key is provisioned.
    fixture.env.clear_key();
    let without_key = Candidate::new("no-key.example.com", "no-key@example.com")
        .username("new-user")
        .password(NEW_SECRET);
    let no_key = fixture.test_save(&without_key).await;
    assert_eq!(no_key.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(fixture.factory.build_count(), 0);
    assert_eq!(fixture.factory.attempt_count(), 0);
    assert!(stored_row(&fixture.store).await == before);
    assert_old_active(&fixture, &initial);
    assert_html_lacks(&no_key.body, &[OLD_SECRET, NEW_SECRET], before.as_ref());
    let new_key_path = write_key(&fixture.dir, "smtp.key", 0x62);
    fixture.env.use_key(&new_key_path);

    let replacement = Candidate::new("rotated.example.com", "rotated@example.com")
        .username("new-user")
        .password(NEW_SECRET)
        .allow_private(true);
    let rotated = fixture.test_save(&replacement).await;
    assert_redirect(&rotated, "/admin/smtp?notice=test-save");
    assert_eq!(fixture.factory.build_count(), 1);
    assert_eq!(fixture.factory.attempt_count(), 1);
    let expected = smtp_settings(
        "rotated.example.com",
        587,
        "rotated@example.com",
        Some("new-user"),
        Some(NEW_SECRET),
        true,
        true,
    );
    let loaded = smtp::load_with_key(fixture.store.pool(), Some(&new_key))
        .await
        .unwrap()
        .unwrap();
    assert!(loaded == expected, "replacement did not use the new key");
    assert!(
        smtp::load_with_key(fixture.store.pool(), Some(&old_key))
            .await
            .is_err()
    );
    assert!(
        smtp::load_with_key(fixture.store.pool(), Some(&new_key))
            .await
            .unwrap()
            .is_some()
    );
    assert_old_active(&fixture, &expected);
    let rotated_row = stored_row(&fixture.store).await;
    let page = fixture.get("/admin/smtp").await;
    assert_html_lacks(&page.body, &[OLD_SECRET, NEW_SECRET], rotated_row.as_ref());

    fixture.env.clear_key();
    let clear_auth = fixture
        .post("/admin/smtp/clear-auth", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&clear_auth, "/admin/smtp?notice=clear-auth");
    let cleared_auth = stored_row(&fixture.store).await.unwrap();
    assert_eq!(cleared_auth.username, None);
    assert!(cleared_auth.password_bytes.is_none());
    assert!(!cleared_auth.delivery_verified);
    assert!(fixture.manager.snapshot().is_configured());
    assert!(!fixture.manager.snapshot().email_delivery_enabled());

    let malformed = fixture.dir.join("malformed.key");
    std::fs::write(&malformed, b"not-a-key").unwrap();
    fixture.env.use_key(&malformed);
    let cleared = fixture
        .post("/admin/smtp/clear", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&cleared, "/admin/smtp?notice=clear");
    assert!(stored_row(&fixture.store).await.is_none());
    assert!(!fixture.manager.snapshot().is_configured());
    assert_eq!(fixture.factory.build_count(), 1, "clear built a transport");
    assert_eq!(fixture.factory.attempt_count(), 1, "clear sent a message");
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await,
        marker_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await,
        import_before
    );
}

#[tokio::test]
async fn dedicated_rate_limit_does_not_block_get_or_clears_or_other_buckets() {
    let fixture = Fixture::memory(Some(old_no_auth())).await;
    let public_before = rate_snapshot(&fixture.public_rate);
    let login_before = rate_snapshot(&fixture.login_rate);

    for index in 0..5 {
        let candidate = Candidate::new(
            &format!("rate-{index}.example.com"),
            &format!("rate-{index}@example.com"),
        );
        let response = fixture.test_save(&candidate).await;
        assert_redirect(&response, "/admin/smtp?notice=test-save");
    }
    assert_eq!(fixture.factory.build_count(), 5);
    assert_eq!(fixture.factory.attempt_count(), 5);

    let limited = fixture
        .test_save(&Candidate::new(
            "limited.example.com",
            "limited@example.com",
        ))
        .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        limited.body,
        Locale::En.admin_copy().smtp_error_rate_limited
    );
    let retry = limited
        .headers
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .expect("Retry-After header")
        .parse::<u64>()
        .unwrap();
    assert!((1..=60).contains(&retry));
    assert_eq!(fixture.factory.build_count(), 5, "sixth build occurred");
    assert_eq!(fixture.factory.attempt_count(), 5, "sixth send occurred");
    assert_eq!(smtp_rate_count(&fixture.smtp_admin), 6);
    assert!(rate_snapshot(&fixture.public_rate) == public_before);
    assert!(rate_snapshot(&fixture.login_rate) == login_before);

    let page = fixture.get("/admin/smtp").await;
    assert_eq!(page.status, StatusCode::OK);
    let clear_auth = fixture
        .post("/admin/smtp/clear-auth", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&clear_auth, "/admin/smtp?notice=clear-auth");
    let clear = fixture
        .post("/admin/smtp/clear", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&clear, "/admin/smtp?notice=clear");
    assert_eq!(fixture.factory.build_count(), 5);
    assert_eq!(fixture.factory.attempt_count(), 5);
    assert!(rate_snapshot(&fixture.public_rate) == public_before);
    assert!(rate_snapshot(&fixture.login_rate) == login_before);
}

#[tokio::test]
async fn clear_auth_then_clear_activate_immediately_and_are_idempotent_without_a_key() {
    let initial = old_auth(OLD_SECRET);
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            initial_key: Some(smtp_key(0x41)),
            key_byte: None,
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let marker_before = meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await;
    let import_before = meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await;

    let clear_auth = fixture
        .post("/admin/smtp/clear-auth", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&clear_auth, "/admin/smtp?notice=clear-auth");
    let row = stored_row(&fixture.store).await.unwrap();
    assert_eq!(row.host, initial.host());
    assert_eq!(row.port, i64::from(initial.port()));
    assert_eq!(row.sender, initial.sender());
    assert!(row.allow_private);
    assert_eq!(row.username, None);
    assert!(row.password_bytes.is_none());
    assert!(!row.delivery_verified);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY)
            .await
            .as_deref(),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED)
    );
    let snapshot = fixture.manager.snapshot();
    let expected = initial.without_auth();
    assert!(
        snapshot
            .settings()
            .is_some_and(|settings| settings == &expected)
    );
    assert_eq!(
        snapshot.sender(),
        initial.sender(),
        "FROM was not preserved"
    );
    assert!(snapshot.is_configured());
    assert!(!snapshot.email_delivery_enabled());
    assert_eq!(fixture.factory.build_count(), 0);
    assert_eq!(fixture.factory.attempt_count(), 0);
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    let page = fixture.get("/admin/smtp").await;
    assert_html_lacks(&page.body, &[OLD_SECRET], Some(&row));

    let clear = fixture
        .post("/admin/smtp/clear", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&clear, "/admin/smtp?notice=clear");
    assert!(stored_row(&fixture.store).await.is_none());
    let snapshot = fixture.manager.snapshot();
    assert!(!snapshot.is_configured());
    assert_eq!(snapshot.sender(), "");
    assert!(!snapshot.email_delivery_enabled());
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY)
            .await
            .as_deref(),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED)
    );

    for path in ["/admin/smtp/clear", "/admin/smtp/clear-auth"] {
        let repeated = fixture.post(path, &clear_form(&fixture.csrf, "yes")).await;
        assert_eq!(repeated.status, StatusCode::SEE_OTHER);
        assert!(stored_row(&fixture.store).await.is_none());
        assert!(!fixture.manager.snapshot().is_configured());
    }
    assert_eq!(fixture.factory.build_count(), 0);
    assert_eq!(fixture.factory.attempt_count(), 0);
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await,
        marker_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await,
        import_before
    );
}

async fn run_clear_race(clear_auth: bool) {
    let initial = old_auth(RACE_SECRET);
    let gate = Arc::new(SendGate::default());
    let fixture = Fixture::file_with(
        Some(initial),
        FixtureOptions {
            initial_key: Some(smtp_key(0x71)),
            key_byte: Some(0x71),
            deadline: Duration::from_secs(30),
            outcomes: vec![FakeOutcome::Gated(Arc::clone(&gate))],
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let candidate = Candidate::new("race.example.com", "race@example.com")
        .port("2727")
        .username("race-user")
        .allow_private(true);
    let test_task = spawn_post(
        fixture.app.clone(),
        fixture.cookie.clone(),
        "/admin/smtp/test-save",
        candidate.form(&fixture.csrf),
    );
    wait_entered(&gate).await;

    // The candidate's pre-send load/status writes have completed at this
    // point. The same observer connection now detects any later commit made
    // by another connection through PRAGMA data_version. Keeping it checked
    // out also prevents clear from committing on the observer itself.
    let mut observer = fixture.store.pool().acquire().await.expect("DB observer");
    let version_before = data_version(&mut observer).await;

    let (path, notice) = if clear_auth {
        ("/admin/smtp/clear-auth", "/admin/smtp?notice=clear-auth")
    } else {
        ("/admin/smtp/clear", "/admin/smtp?notice=clear")
    };
    // A complete outer poll proves dispatch, but cannot identify which
    // internal await returned Pending. Without a production hook we cannot
    // prove that clear itself is queued on admin_lock. We therefore combine
    // this checkpoint with an external mutex probe, the active blocked send,
    // incomplete responses and SQLite data_version. The post-release ordering
    // below remains a behavioral assertion, not a claim of internal visibility.
    let (clear_task, clear_probe) = spawn_probed_post(
        fixture.app.clone(),
        fixture.cookie.clone(),
        path,
        clear_form(&fixture.csrf, "yes"),
    );
    clear_probe.wait_for_poll(1).await;
    assert!(clear_probe.polls() >= 1, "clear was not dispatched/polled");
    assert!(
        !clear_probe.is_finished(),
        "clear response completed before the candidate was released"
    );
    assert!(
        !clear_task.is_finished(),
        "clear completed while test-save held the admin mutex"
    );
    assert!(
        !test_task.is_finished(),
        "test-save completed while its fake send was blocked"
    );
    assert!(
        admin_lock_is_pending(&fixture.manager),
        "admin mutex was available during the blocked candidate send"
    );
    assert_eq!(
        fixture.factory.active(),
        1,
        "candidate send was no longer active at the race checkpoint"
    );
    assert!(
        !gate.open.load(Ordering::SeqCst),
        "candidate gate opened before the race checkpoint"
    );
    assert!(
        stored_row(&fixture.store).await == before,
        "either mutation committed before the candidate was released"
    );
    let version_after = data_version(&mut observer).await;
    assert_eq!(
        version_after, version_before,
        "another DB connection committed during the clear dispatch window"
    );
    // Bookend the observation window: the mutex and fake send must still be
    // in the same blocked state after the DB reads as before them.
    assert!(
        admin_lock_is_pending(&fixture.manager),
        "admin mutex became available during the race checkpoint"
    );
    assert_eq!(
        fixture.factory.active(),
        1,
        "candidate send finished during the race checkpoint"
    );
    assert!(
        !gate.open.load(Ordering::SeqCst),
        "candidate gate opened during the race checkpoint"
    );
    drop(observer);

    gate.release();
    let tested = join_response(test_task).await;
    assert_redirect(&tested, "/admin/smtp?notice=test-save");
    let cleared = join_response(clear_task).await;
    assert_redirect(&cleared, notice);
    assert_eq!(fixture.factory.build_count(), 1);
    assert_eq!(fixture.factory.attempt_count(), 1);
    assert_eq!(fixture.factory.max_active(), 1);
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);

    if clear_auth {
        let expected = smtp_settings(
            "race.example.com",
            2727,
            "race@example.com",
            Some("race-user"),
            Some(RACE_SECRET),
            true,
            true,
        )
        .without_auth();
        let row = stored_row(&fixture.store).await.unwrap();
        assert_eq!(row.username, None);
        assert!(row.password_bytes.is_none());
        assert!(!row.delivery_verified);
        let snapshot = fixture.manager.snapshot();
        assert!(
            snapshot
                .settings()
                .is_some_and(|settings| settings == &expected)
        );
        assert_eq!(snapshot.sender(), "race@example.com");
        assert!(!snapshot.email_delivery_enabled());
        assert_eq!(
            meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY)
                .await
                .as_deref(),
            Some(smtp::SMTP_RUNTIME_UNVERIFIED)
        );
    } else {
        assert!(stored_row(&fixture.store).await.is_none());
        assert!(!fixture.manager.snapshot().is_configured());
        assert_eq!(fixture.manager.snapshot().sender(), "");
        assert_eq!(
            meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY)
                .await
                .as_deref(),
            Some(smtp::SMTP_RUNTIME_UNCONFIGURED)
        );
    }
    assert_db_and_wal_lack(fixture.db_path(), &[RACE_SECRET]);
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_and_clear_auth_wait_for_blocked_test_save_then_win() {
    run_clear_race(false).await;
    run_clear_race(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_test_saves_are_serialized_with_coherent_settings_and_transport() {
    let gate = Arc::new(SendGate::default());
    let fixture = Fixture::file_with(
        Some(old_no_auth()),
        FixtureOptions {
            deadline: Duration::from_secs(30),
            outcomes: vec![FakeOutcome::Gated(Arc::clone(&gate)), FakeOutcome::Success],
            ..Default::default()
        },
    )
    .await;
    let first_candidate = Candidate::new("first.example.com", "first@example.com").port("2101");
    let second_candidate = Candidate::new("second.example.com", "second@example.com").port("2202");
    let first = spawn_post(
        fixture.app.clone(),
        fixture.cookie.clone(),
        "/admin/smtp/test-save",
        first_candidate.form(&fixture.csrf),
    );
    wait_entered(&gate).await;
    let second = spawn_post(
        fixture.app.clone(),
        fixture.cookie.clone(),
        "/admin/smtp/test-save",
        second_candidate.form(&fixture.csrf),
    );

    // The second request passed auth, CSRF and the dedicated rate check; it
    // must now wait for the same admin mutex as the blocked first request.
    fixture.wait_for_rate_count(2).await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    assert!(
        !second.is_finished(),
        "second test-save bypassed admin_lock"
    );
    assert_eq!(fixture.factory.build_count(), 1);
    assert_eq!(fixture.factory.max_active(), 1);

    gate.release();
    let first_response = join_response(first).await;
    let second_response = join_response(second).await;
    assert_redirect(&first_response, "/admin/smtp?notice=test-save");
    assert_redirect(&second_response, "/admin/smtp?notice=test-save");
    assert_eq!(fixture.factory.build_count(), 2);
    assert_eq!(fixture.factory.attempt_count(), 2);
    assert_eq!(fixture.factory.max_active(), 1);
    assert_eq!(fixture.old_mail.attempt_count(), 0);

    let captured = fixture.factory.captured();
    assert_eq!(captured.len(), 2);
    let snapshot = fixture.manager.snapshot();
    assert!(
        snapshot
            .settings()
            .is_some_and(|settings| settings == &captured[1].settings),
        "last serialized candidate did not win coherently"
    );
    assert_eq!(snapshot.sender(), "second@example.com");
    let row = stored_row(&fixture.store).await.unwrap();
    assert_eq!(row.host, "second.example.com");
    assert_eq!(row.port, 2202);
    assert_eq!(row.sender, "second@example.com");
    assert!(row.delivery_verified);

    let first_mail = fixture.factory.transport(1);
    let second_mail = fixture.factory.transport(2);
    assert_eq!(first_mail.attempt_count(), 1);
    assert_eq!(second_mail.attempt_count(), 1);
    send_probe(&snapshot).await;
    assert_eq!(
        first_mail.attempt_count(),
        1,
        "old candidate received probe"
    );
    assert_eq!(
        second_mail.attempt_count(),
        2,
        "active candidate missed probe"
    );
    for mail in [first_mail, second_mail] {
        for attempt in mail.attempts() {
            let build = &captured[attempt.generation - 1];
            assert_eq!(attempt.host, build.settings.host());
            assert_eq!(attempt.port, build.settings.port());
            assert_eq!(attempt.sender, build.settings.sender());
        }
    }
}

async fn run_rollback(test_save: bool) {
    let initial = old_no_auth();
    let fixture = Fixture::memory_with(
        Some(initial.clone()),
        FixtureOptions {
            key_byte: Some(0x81),
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let before = stored_row(&fixture.store).await;
    let marker_before = meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await;
    let import_before = meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await;
    let runtime_before = meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await;
    sqlx::query(
        "CREATE TRIGGER synthetic_fail_smtp_admin_runtime \
         BEFORE UPDATE ON app_meta WHEN NEW.key = 'smtp_runtime_status' \
         BEGIN SELECT RAISE(ABORT, 'synthetic-admin-smtp-trigger-08-05-d110'); END",
    )
    .execute(fixture.store.pool())
    .await
    .unwrap();

    if test_save {
        // Nonblank auth avoids the blank-password runtime load, ensuring the
        // trigger fires in save_prepared only after one candidate attempt.
        let candidate = Candidate::new("rollback.example.com", "rollback@example.com")
            .username("rollback-user")
            .password(ROLLBACK_SECRET);
        let response = fixture.test_save(&candidate).await;
        assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(fixture.factory.build_count(), 1);
        assert_eq!(fixture.factory.attempt_count(), 1);
        assert!(!response.body.contains(TRIGGER_DETAIL));
        assert!(!response.body.contains("RAISE"));
        assert!(!response.body.contains("app_meta"));
        assert_html_lacks(&response.body, &[ROLLBACK_SECRET], before.as_ref());

        // The old RAM snapshot remains usable and distinct from candidate.
        send_probe(&fixture.manager.snapshot()).await;
        assert_eq!(fixture.old_mail.attempt_count(), 1);
        assert_eq!(fixture.factory.transport(1).attempt_count(), 1);
    } else {
        let response = fixture
            .post("/admin/smtp/clear", &clear_form(&fixture.csrf, "yes"))
            .await;
        assert_eq!(response.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(fixture.factory.build_count(), 0);
        assert_eq!(fixture.factory.attempt_count(), 0);
        assert_eq!(fixture.old_mail.attempt_count(), 0);
        assert!(!response.body.contains(TRIGGER_DETAIL));
        assert!(!response.body.contains("RAISE"));
        assert!(!response.body.contains("app_meta"));
    }

    assert!(stored_row(&fixture.store).await == before);
    assert_old_active(&fixture, &initial);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_MARKER).await,
        marker_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_IMPORT_STATUS_KEY).await,
        import_before
    );
    assert_eq!(
        meta(&fixture.store, smtp::SMTP_RUNTIME_STATUS_KEY).await,
        runtime_before
    );
}

#[tokio::test]
async fn runtime_trigger_rolls_back_test_save_and_clear_together() {
    run_rollback(true).await;
    run_rollback(false).await;
}

async fn reload_after_test_save() {
    let fixture = Fixture::file_with(Some(old_no_auth()), FixtureOptions::default()).await;
    let candidate = Candidate::new("reload.example.com", "reload@example.com").port("2828");
    let response = fixture.test_save(&candidate).await;
    assert_redirect(&response, "/admin/smtp?notice=test-save");
    fixture.close_store().await;
    // This reloads committed state; it does not claim to inject a panic after
    // commit inside the handler without a production hook.
    assert_reload_cycle(
        &fixture,
        ReloadExpected::Verified {
            host: "reload.example.com".to_string(),
            sender: "reload@example.com".to_string(),
        },
    )
    .await;
}

async fn reload_after_clear_auth() {
    let initial = old_auth(OLD_SECRET);
    let fixture = Fixture::file_with(
        Some(initial.clone()),
        FixtureOptions {
            initial_key: Some(smtp_key(0x91)),
            key_byte: Some(0x91),
            ..Default::default()
        },
    )
    .await;
    let response = fixture
        .post("/admin/smtp/clear-auth", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&response, "/admin/smtp?notice=clear-auth");
    assert_eq!(fixture.factory.build_count(), 0);
    fixture.close_store().await;
    assert_reload_cycle(
        &fixture,
        ReloadExpected::Unverified {
            host: initial.host().to_string(),
            sender: initial.sender().to_string(),
        },
    )
    .await;
}

async fn reload_after_clear() {
    let fixture = Fixture::file_with(Some(old_no_auth()), FixtureOptions::default()).await;
    let response = fixture
        .post("/admin/smtp/clear", &clear_form(&fixture.csrf, "yes"))
        .await;
    assert_redirect(&response, "/admin/smtp?notice=clear");
    assert_eq!(fixture.factory.build_count(), 0);
    fixture.close_store().await;
    assert_reload_cycle(&fixture, ReloadExpected::Unconfigured).await;
}

#[tokio::test]
async fn committed_admin_states_reload_without_valid_or_malformed_legacy_reimport() {
    reload_after_test_save().await;
    reload_after_clear_auth().await;
    reload_after_clear().await;
}

#[tokio::test]
async fn db_and_wal_never_contain_unique_plaintext_after_success_or_failure() {
    let initial = old_auth(SCAN_OLD_SECRET);
    let new_key = smtp_key(0x92);
    let fixture = Fixture::file_with(
        Some(initial),
        FixtureOptions {
            initial_key: Some(smtp_key(0x91)),
            key_byte: Some(0x92),
            outcomes: vec![
                FakeOutcome::Success,
                FakeOutcome::Error(TransportError::Connect),
            ],
            ..Default::default()
        },
    )
    .await;
    let outbox = seed_outbox(&fixture.store).await;
    let outbox_before = outbox_state(&fixture.store, outbox).await;
    let secrets = [SCAN_OLD_SECRET, SCAN_NEW_SECRET, SCAN_FAILED_SECRET];

    let success = Candidate::new("scan-new.example.com", "scan-new@example.com")
        .username("scan-user")
        .password(SCAN_NEW_SECRET);
    let saved = fixture.test_save(&success).await;
    assert_redirect(&saved, "/admin/smtp?notice=test-save");
    let loaded = smtp::load_with_key(fixture.store.pool(), Some(&new_key))
        .await
        .unwrap()
        .unwrap();
    assert!(
        loaded.password().map(SecretString::expose) == Some(SCAN_NEW_SECRET),
        "successful replacement did not round-trip"
    );
    let saved_row = stored_row(&fixture.store).await;
    let page = fixture.get("/admin/smtp").await;
    assert_html_lacks(&page.body, &secrets, saved_row.as_ref());
    assert_db_and_wal_lack(fixture.db_path(), &secrets);

    let failure = Candidate::new("scan-failed.example.com", "scan-failed@example.com")
        .username("scan-user")
        .password(SCAN_FAILED_SECRET);
    let failed = fixture.test_save(&failure).await;
    assert_eq!(failed.status, StatusCode::BAD_GATEWAY);
    assert_html_lacks(&failed.body, &secrets, saved_row.as_ref());
    assert!(stored_row(&fixture.store).await == saved_row);
    assert!(outbox_state(&fixture.store, outbox).await == outbox_before);
    assert_eq!(fixture.factory.build_count(), 2);
    assert_eq!(fixture.factory.attempt_count(), 2);
    assert_eq!(fixture.old_mail.attempt_count(), 0);
    assert_db_and_wal_lack(fixture.db_path(), &secrets);
}
