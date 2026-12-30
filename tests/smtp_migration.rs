//! Phase 8 D1/D4/D8/D10: tolerant, marker-first legacy SMTP cut-over.
//!
//! Every secret below is synthetic. Boot tests serialize and isolate the
//! process-global key-provisioning and legacy SMTP variables.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ::config::{Map, Value, ValueKind};
use bookie::calendar::writer::NoopWriter;
use bookie::config::{
    FileConfig, LegacySmtpConfig, RuntimeConfig, ServerSection, load_config, resolve,
};
use bookie::crypto::SmtpKey;
use bookie::db::smtp::ImportOutcome;
use bookie::db::{Store, models, smtp};
use bookie::email::drain::drain_once;
use bookie::email::manager::SmtpManager;
use bookie::email::settings::SmtpSettings;
use bookie::secrets::SecretString;
use chrono::Utc;

const SECRET: &str = "synthetic-migration-password-08-04-a71c";
const ADMIN_SECRET: &str = "synthetic-admin-password-08-04-b82d";
const LEGACY_SECRET: &str = "synthetic-legacy-password-08-04-c93e";
const ORIGINAL_SECRET: &str = "synthetic-original-password-08-04-d04f";
const NEW_SECRET: &str = "synthetic-replacement-password-08-04-e15a";
const ENV_SECRET: &str = "synthetic-env-password-08-07-f606";
const ENV_REIMPORT_SECRET: &str = "synthetic-env-reimport-password-08-07-a717";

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
            "bookie-smtp-migration-{}-{}-{}",
            tag,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn join(&self, name: impl AsRef<Path>) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.path).ok();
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
            smtp_key: std::env::var_os(bookie::crypto::SMTP_KEY_FILE_ENV),
            credentials: std::env::var_os("CREDENTIALS_DIRECTORY"),
            legacy: LEGACY_ENV_KEYS
                .iter()
                .map(|key| (*key, std::env::var_os(*key)))
                .collect(),
        };
        // SAFETY: every test in this binary that boots or loads provisioned
        // keys holds ENV_LOCK, and the original values are restored on drop.
        unsafe {
            std::env::remove_var(bookie::crypto::SMTP_KEY_FILE_ENV);
            std::env::remove_var("CREDENTIALS_DIRECTORY");
            for key in LEGACY_ENV_KEYS {
                std::env::remove_var(key);
            }
        }
        guard
    }

    fn use_key(&self, path: &Path) {
        // SAFETY: serialized by ENV_LOCK; see `isolated`.
        unsafe { std::env::set_var(bookie::crypto::SMTP_KEY_FILE_ENV, path.as_os_str()) };
    }

    fn set_legacy(&self, values: [&str; 6]) {
        // SAFETY: serialized by ENV_LOCK; `isolated` captured every original
        // value and Drop restores all six after this fixture.
        unsafe {
            for (key, value) in LEGACY_ENV_KEYS.into_iter().zip(values) {
                std::env::set_var(key, value);
            }
        }
    }

    fn clear_key(&self) {
        // SAFETY: serialized by ENV_LOCK; see `isolated`.
        unsafe { std::env::remove_var(bookie::crypto::SMTP_KEY_FILE_ENV) };
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: serialized by ENV_LOCK and restores the captured process
        // state rather than leaking synthetic key paths into other tests.
        unsafe {
            match &self.smtp_key {
                Some(value) => std::env::set_var(bookie::crypto::SMTP_KEY_FILE_ENV, value),
                None => std::env::remove_var(bookie::crypto::SMTP_KEY_FILE_ENV),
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
    let hex = format!("{byte:02x}").repeat(32);
    std::fs::write(&path, format!("{hex}\n")).unwrap();
    path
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

fn valid_legacy(host: &str, port: i64, sender: &str, password: Option<&str>) -> LegacySmtpConfig {
    let mut entries = vec![
        ("host", text(host)),
        ("port", ValueKind::I64(port)),
        ("from", text(sender)),
        ("allow_private", ValueKind::Boolean(true)),
    ];
    if let Some(password) = password {
        entries.push(("username", text("fixture-user")));
        entries.push(("password", text(password)));
    }
    legacy(&entries)
}

fn auth_settings(host: &str, sender: &str, password: &str, verified: bool) -> SmtpSettings {
    SmtpSettings::new(
        host.to_string(),
        587,
        sender.to_string(),
        Some("fixture-user".to_string()),
        Some(SecretString::new(password.to_string())),
        true,
        verified,
    )
    .unwrap()
}

fn no_auth_settings() -> SmtpSettings {
    SmtpSettings::new(
        "smtp.example.com".to_string(),
        587,
        "book@example.com".to_string(),
        None,
        None,
        false,
        false,
    )
    .unwrap()
}

type Booted = (Store, RuntimeConfig, Arc<SmtpManager>);

async fn boot(db: &Path, legacy_smtp: LegacySmtpConfig) -> Booted {
    let file = FileConfig {
        server: ServerSection {
            db_path: db.to_string_lossy().into_owned(),
            ..Default::default()
        },
        ..Default::default()
    };
    let cfg = resolve(file).expect("core config resolves");
    bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("SMTP failures must not abort boot")
}

async fn boot_file(db: &Path, mut file: FileConfig) -> Booted {
    file.server.db_path = db.to_string_lossy().into_owned();
    let legacy_smtp = file.smtp.clone();
    let cfg = resolve(file).expect("malformed legacy SMTP must not abort resolve");
    bookie::boot_open(cfg, legacy_smtp)
        .await
        .expect("SMTP failures must not abort boot")
}

async fn meta(store: &Store, key: &str) -> Option<String> {
    models::meta_get(store.pool(), key).await.unwrap()
}

async fn assert_status_pair(
    store: &Store,
    import_history: Option<&str>,
    runtime_status: Option<&str>,
) {
    assert_eq!(
        meta(store, smtp::SMTP_IMPORT_STATUS_KEY).await.as_deref(),
        import_history,
        "legacy import history changed unexpectedly"
    );
    assert_eq!(
        meta(store, smtp::SMTP_RUNTIME_STATUS_KEY).await.as_deref(),
        runtime_status,
        "unexpected SMTP runtime status"
    );
}

async fn settings_count(store: &Store) -> i64 {
    sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM smtp_settings WHERE id = 1")
        .fetch_one(store.pool())
        .await
        .unwrap()
        .0
}

fn assert_db_and_wal_lack(db: &Path, secrets: &[&str]) {
    for suffix in ["", "-wal"] {
        let path = PathBuf::from(format!("{}{suffix}", db.display()));
        assert!(path.exists(), "missing DB/WAL fixture: {}", path.display());
        let bytes = std::fs::read(&path).unwrap();
        for secret in secrets {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes()),
                "synthetic plaintext found in {}",
                path.display()
            );
        }
    }
}

async fn seed_due_email(store: &Store) -> i64 {
    let (event_type_id,): (i64,) = sqlx::query_as(
        "INSERT INTO event_types (slug, title, duration_min, slot_increment_min) \
         VALUES ('fixture', 'Fixture', 30, 15) RETURNING id",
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

#[tokio::test]
async fn empty_import_is_marked_and_never_reimports() {
    let _lock = ENV_LOCK.lock().await;
    let _env = EnvGuard::isolated();
    let dir = TestDir::new("empty");
    let db = dir.join("bookie.db");

    let (store, _cfg, manager) = boot(&db, LegacySmtpConfig::default()).await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_EMPTY),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(settings_count(&store).await, 0);
    assert!(!manager.snapshot().is_configured());
    drop(store);

    let (store, _cfg, manager) = boot(
        &db,
        valid_legacy("later.example.com", 587, "later@example.com", None),
    )
    .await;
    assert_eq!(
        settings_count(&store).await,
        0,
        "marker must win over new legacy values"
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_EMPTY),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert!(!manager.snapshot().is_configured());
    drop(store);

    let blank_db = dir.join("blank.db");
    let blank = legacy(&[("host", text("  ")), ("password", text(""))]);
    let (store, _cfg, manager) = boot(&blank_db, blank).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_EMPTY),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(settings_count(&store).await, 0);
    assert!(!manager.snapshot().is_configured());
}

#[tokio::test]
async fn valid_import_is_unverified_redacted_and_leaves_email_pending() {
    let _lock = ENV_LOCK.lock().await;
    let env = EnvGuard::isolated();
    let dir = TestDir::new("valid");
    let key_path = write_key(&dir, "smtp.key", 0x31);
    env.use_key(&key_path);
    let db = dir.join("bookie.db");
    let legacy = valid_legacy("127.0.0.1", 9, "book@example.com", Some(SECRET));

    let file_debug = format!(
        "{:?}",
        FileConfig {
            smtp: legacy.clone(),
            ..Default::default()
        }
    );
    let (store, cfg, manager) = boot(&db, legacy.clone()).await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    let (verified,): (bool,) =
        sqlx::query_as("SELECT delivery_verified FROM smtp_settings WHERE id = 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(!verified, "legacy import must never mark delivery verified");

    let snapshot = manager.snapshot();
    let settings = snapshot.settings().expect("imported snapshot");
    assert_eq!(settings.host(), "127.0.0.1");
    assert_eq!(settings.port(), 9);
    assert_eq!(settings.sender(), "book@example.com");
    assert_eq!(settings.password().map(SecretString::expose), Some(SECRET));
    assert!(settings.allow_private());
    assert!(!settings.delivery_verified());
    assert!(snapshot.is_configured());
    assert!(!snapshot.email_delivery_enabled());

    for debug in [
        format!("{legacy:?}"),
        file_debug,
        format!("{cfg:?}"),
        format!("{settings:?}"),
        format!("{snapshot:?}"),
        format!("{manager:?}"),
    ] {
        assert!(!debug.contains(SECRET), "Debug leaked a synthetic password");
    }
    assert!(format!("{legacy:?}").contains("<redacted>"));
    assert_db_and_wal_lack(&db, &[SECRET]);

    let outbox_id = seed_due_email(&store).await;
    let writer = NoopWriter;
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-07T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let report = drain_once(store.pool(), &snapshot, &writer, &cfg, now, 50)
        .await
        .unwrap();
    assert_eq!(report.processed, 0);
    assert_eq!(report.sent, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.dead, 0);
    let (status, attempts, next_retry_at, last_error): (String, i64, String, Option<String>) =
        sqlx::query_as(
            "SELECT status, attempts, next_retry_at, last_error FROM email_outbox WHERE id = ?",
        )
        .bind(outbox_id)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(status, "pending");
    assert_eq!(attempts, 0, "unverified import must not claim email");
    assert_eq!(next_retry_at, "2000-01-01T00:00:00");
    assert_eq!(
        last_error, None,
        "unverified import must not dead-letter email"
    );
    assert_db_and_wal_lack(&db, &[SECRET]);
}

#[tokio::test]
async fn environment_import_is_end_to_end_and_marker_blocks_reimport() {
    let _lock = ENV_LOCK.lock().await;
    let env = EnvGuard::isolated();
    let dir = TestDir::new("env");
    let key_path = write_key(&dir, "smtp.key", 0x87);
    env.use_key(&key_path);
    let db = dir.join("bookie.db");
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "").unwrap();

    const HOST: &str = "env-only-08-07.invalid";
    const PORT: &str = "2525";
    const USERNAME: &str = "env-only-user-08-07";
    const FROM: &str = "env-only-08-07@example.com";

    env.set_legacy([HOST, PORT, USERNAME, ENV_SECRET, FROM, "true"]);

    // load_config adds config::Environment with the BOOKIE/__ separators. The
    // empty explicit file excludes host files, so every SMTP value below can
    // only have come from the six variables above.
    let file = load_config(&config_path).expect("env-only legacy SMTP loads");
    let legacy = file.smtp.clone();
    let legacy_debug = format!("{legacy:?}");
    let file_debug = format!("{file:?}");
    assert!(legacy_debug.contains("<redacted>"));
    assert!(file_debug.contains("<redacted>"));
    for debug in [&legacy_debug, &file_debug] {
        assert!(!debug.contains(ENV_SECRET), "Debug leaked the env password");
    }

    let (store, cfg, manager) = boot_file(&db, file).await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    assert_eq!(settings_count(&store).await, 1);
    let (verified,): (bool,) =
        sqlx::query_as("SELECT delivery_verified FROM smtp_settings WHERE id = 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(!verified, "env import must never mark delivery verified");

    let snapshot = manager.snapshot();
    let settings = snapshot.settings().expect("env-imported snapshot");
    assert_eq!(settings.host(), HOST);
    assert_eq!(settings.port(), PORT.parse::<u16>().unwrap());
    assert_eq!(settings.sender(), FROM);
    assert_eq!(settings.username(), Some(USERNAME));
    assert_eq!(
        settings.password().map(SecretString::expose),
        Some(ENV_SECRET)
    );
    assert!(settings.allow_private());
    assert!(!settings.delivery_verified());
    assert!(snapshot.is_configured());
    assert!(!snapshot.email_delivery_enabled());
    let expected = settings.clone();

    // RuntimeConfig intentionally has no `smtp` member. Unique sentinels also
    // guard against reintroducing an env-backed runtime fallback beside the
    // one-time imported manager snapshot.
    let runtime_debug = format!("{cfg:?}");
    for value in [HOST, USERNAME, ENV_SECRET, FROM] {
        assert!(
            !runtime_debug.contains(value),
            "RuntimeConfig retained an SMTP env value"
        );
    }
    for debug in [
        legacy_debug,
        file_debug,
        runtime_debug,
        format!("{settings:?}"),
        format!("{snapshot:?}"),
        format!("{manager:?}"),
    ] {
        assert!(!debug.contains(ENV_SECRET), "Debug leaked the env password");
    }
    assert_db_and_wal_lack(&db, &[ENV_SECRET]);
    drop(store);

    // Every value changes and several are malformed. Marker-first boot must
    // ignore all of them before parsing, preserving both settings and history.
    const REIMPORT_HOST: &str = "reimport-env-08-07.invalid";
    const REIMPORT_USERNAME: &str = "reimport-env-user-08-07";
    env.set_legacy([
        REIMPORT_HOST,
        "not-a-port",
        REIMPORT_USERNAME,
        ENV_REIMPORT_SECRET,
        "reimport-not-an-email",
        "not-a-boolean",
    ]);
    let second_file = load_config(&config_path).expect("malformed legacy env remains raw");
    let second_file_debug = format!("{second_file:?}");
    assert!(second_file_debug.contains("<redacted>"));
    assert!(!second_file_debug.contains(ENV_REIMPORT_SECRET));

    let (store, _cfg, second_manager) = boot_file(&db, second_file).await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    assert_eq!(settings_count(&store).await, 1);
    let second_snapshot = second_manager.snapshot();
    assert_eq!(
        second_snapshot.settings(),
        Some(&expected),
        "different/malformed env values must not reimport over the marker"
    );
    assert!(!second_snapshot.email_delivery_enabled());
    let second_manager_debug = format!("{second_manager:?}");
    assert!(!second_manager_debug.contains(ENV_SECRET));
    assert!(!second_manager_debug.contains(ENV_REIMPORT_SECRET));
    assert_db_and_wal_lack(&db, &[ENV_SECRET, ENV_REIMPORT_SECRET]);

    // No drain or candidate-test call is made: this fixture performs no SMTP
    // network I/O. EnvGuard restores the key and all six original variables.
}

#[tokio::test]
async fn malformed_file_values_are_retryable_and_never_persist_plaintext() {
    let _lock = ENV_LOCK.lock().await;
    let env = EnvGuard::isolated();
    let dir = TestDir::new("retry");
    let db = dir.join("bookie.db");
    let config_path = dir.join("config.toml");
    std::fs::write(
        &config_path,
        format!(
            "[smtp]\nhost = \"smtp.example.com\"\nport = 587.0\nfrom = \"book@example.com\"\nusername = \"fixture-user\"\npassword = \"{SECRET}\"\n"
        ),
    )
    .unwrap();

    let file = load_config(&config_path).expect("raw Value accepts a malformed port");
    assert!(!format!("{file:?}").contains(SECRET));
    let (store, cfg, manager) = boot_file(&db, file).await;
    assert!(!format!("{cfg:?}").contains(SECRET));
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_INVALID),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(meta(&store, smtp::SMTP_IMPORT_MARKER).await, None);
    assert_eq!(settings_count(&store).await, 0);
    assert!(!manager.snapshot().is_configured());
    assert_db_and_wal_lack(&db, &[SECRET]);
    drop(store);

    let key_path = write_key(&dir, "smtp.key", 0x32);
    env.use_key(&key_path);
    std::fs::write(
        &config_path,
        format!(
            "[smtp]\nhost = \"smtp.example.com\"\nport = \"587\"\nallow_private = \"true\"\nfrom = \"book@example.com\"\nusername = \"fixture-user\"\npassword = \"{SECRET}\"\n"
        ),
    )
    .unwrap();
    let file = load_config(&config_path).expect("corrected raw config loads");
    let (store, _cfg, manager) = boot_file(&db, file).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    let snapshot = manager.snapshot();
    let settings = snapshot.settings().expect("retry imported settings");
    assert_eq!(settings.port(), 587);
    assert!(settings.allow_private());
    assert!(!settings.delivery_verified());
    assert!(!snapshot.email_delivery_enabled());
    assert_db_and_wal_lack(&db, &[SECRET]);
}

#[tokio::test]
async fn strict_raw_value_types_and_unknown_keys_are_rejected() {
    let _lock = ENV_LOCK.lock().await;
    let _env = EnvGuard::isolated();
    let dir = TestDir::new("strict");

    let base = || {
        vec![
            ("host", text("smtp.example.com")),
            ("from", text("book@example.com")),
        ]
    };
    let mut cases = vec![raw(text("not-a-table"))];

    let mut entries = base();
    entries.push(("unexpected", ValueKind::Nil));
    cases.push(legacy(&entries));

    let mut entries = base();
    entries[0].1 = ValueKind::I64(25);
    cases.push(legacy(&entries));

    for port in [
        ValueKind::Float(587.0),
        ValueKind::Boolean(true),
        ValueKind::I64(0),
        ValueKind::I64(65_536),
    ] {
        let mut entries = base();
        entries.push(("port", port));
        cases.push(legacy(&entries));
    }

    let mut entries = base();
    entries.push(("allow_private", ValueKind::I64(1)));
    cases.push(legacy(&entries));

    let mut entries = base();
    entries[1].1 = text("Book <book@example.com>");
    cases.push(legacy(&entries));

    let mut entries = base();
    entries.push(("username", text("fixture-user")));
    cases.push(legacy(&entries));

    for (index, legacy) in cases.into_iter().enumerate() {
        let db = dir.join(format!("strict-{index}.db"));
        let (store, _cfg, manager) = boot(&db, legacy).await;
        assert_eq!(
            meta(&store, smtp::SMTP_IMPORT_STATUS_KEY).await.as_deref(),
            Some(smtp::SMTP_STATUS_INVALID),
            "raw case {index} must fail closed"
        );
        assert_eq!(
            meta(&store, smtp::SMTP_RUNTIME_STATUS_KEY).await.as_deref(),
            Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
            "invalid import must not invent a runtime configuration: case {index}"
        );
        assert_eq!(meta(&store, smtp::SMTP_IMPORT_MARKER).await, None);
        assert_eq!(settings_count(&store).await, 0);
        assert!(!manager.snapshot().is_configured());
    }
}

#[tokio::test]
async fn existing_admin_row_wins_without_marker_and_before_legacy_key_use() {
    let _lock = ENV_LOCK.lock().await;
    let env = EnvGuard::isolated();
    let dir = TestDir::new("existing");
    let key_path = write_key(&dir, "smtp.key", 0x41);
    env.use_key(&key_path);
    let db = dir.join("bookie.db");
    let store = Store::connect(&db).await.unwrap();
    let admin = auth_settings("admin.example.com", "admin@example.com", ADMIN_SECRET, true);
    smtp::save(store.pool(), &admin).await.unwrap();
    sqlx::query("DELETE FROM app_meta WHERE key = ?")
        .bind(smtp::SMTP_IMPORT_MARKER)
        .execute(store.pool())
        .await
        .unwrap();

    // No key is provisioned for this import attempt. Existing admin state must
    // return before key loading/encryption and must remain completely unchanged.
    env.clear_key();
    let legacy_settings = auth_settings(
        "legacy.example.com",
        "legacy@example.com",
        LEGACY_SECRET,
        false,
    );
    assert_eq!(
        smtp::import(store.pool(), &legacy_settings).await.unwrap(),
        ImportOutcome::ExistingSettings
    );
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_EXISTING),
        Some(smtp::SMTP_RUNTIME_VERIFIED),
    )
    .await;
    assert_eq!(
        smtp::load_with_key(store.pool(), Some(&smtp_key(0x41)))
            .await
            .unwrap(),
        Some(admin.clone())
    );
    drop(store);

    // The marker now makes even malformed legacy input inert on a real boot.
    env.use_key(&key_path);
    let malformed = legacy(&[
        ("host", text("legacy.example.com")),
        ("port", ValueKind::Float(587.0)),
        ("password", text(LEGACY_SECRET)),
    ]);
    let (store, _cfg, manager) = boot(&db, malformed).await;
    let snapshot = manager.snapshot();
    assert_eq!(snapshot.settings(), Some(&admin));
    assert!(snapshot.email_delivery_enabled());
    let view = smtp::admin_view(store.pool()).await.unwrap().unwrap();
    assert_eq!(view.host, "admin.example.com");
    assert_eq!(view.sender, "admin@example.com");
    assert!(view.delivery_verified);
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_EXISTING),
        Some(smtp::SMTP_RUNTIME_VERIFIED),
    )
    .await;
    assert_db_and_wal_lack(&db, &[ADMIN_SECRET, LEGACY_SECRET]);
}

#[tokio::test]
async fn missing_key_is_retryable_and_valid_key_completes_import() {
    let _lock = ENV_LOCK.lock().await;
    let env = EnvGuard::isolated();
    let dir = TestDir::new("missing-key");
    let db = dir.join("bookie.db");
    let legacy = valid_legacy("smtp.example.com", 587, "book@example.com", Some(SECRET));

    let (store, _cfg, manager) = boot(&db, legacy.clone()).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_KEY_ERROR),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(meta(&store, smtp::SMTP_IMPORT_MARKER).await, None);
    assert_eq!(settings_count(&store).await, 0);
    assert!(!manager.snapshot().is_configured());
    assert_db_and_wal_lack(&db, &[SECRET]);
    drop(store);

    let key_path = write_key(&dir, "smtp.key", 0x51);
    env.use_key(&key_path);
    let (store, _cfg, manager) = boot(&db, legacy).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    let snapshot = manager.snapshot();
    assert!(!snapshot.email_delivery_enabled());
    assert_eq!(
        snapshot
            .settings()
            .and_then(|settings| settings.password())
            .map(SecretString::expose),
        Some(SECRET)
    );
    assert_db_and_wal_lack(&db, &[SECRET]);
}

#[tokio::test]
async fn wrong_key_degrades_boot_and_nonblank_rotation_then_clear_recovers() {
    let _lock = ENV_LOCK.lock().await;
    let env = EnvGuard::isolated();
    let dir = TestDir::new("rotation");
    let old_key_path = write_key(&dir, "old.key", 0x61);
    let new_key_path = write_key(&dir, "new.key", 0x62);
    let db = dir.join("bookie.db");

    env.use_key(&old_key_path);
    let (store, _cfg, _manager) = boot(
        &db,
        valid_legacy(
            "old.example.com",
            587,
            "old@example.com",
            Some(ORIGINAL_SECRET),
        ),
    )
    .await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    drop(store);

    env.use_key(&new_key_path);
    let (store, _cfg, manager) = boot(&db, raw(ValueKind::Boolean(true))).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_KEY_ERROR),
    )
    .await;
    assert!(!manager.snapshot().is_configured());
    let view = smtp::admin_view(store.pool()).await.unwrap().unwrap();
    assert_eq!(view.host, "old.example.com");
    assert!(view.has_password);
    assert!(!view.delivery_verified);

    // A verified replacement heals runtime health in the save transaction but
    // deliberately leaves the original legacy import history untouched.
    let replacement = auth_settings("new.example.com", "new@example.com", NEW_SECRET, true);
    smtp::save(store.pool(), &replacement).await.unwrap();
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_VERIFIED),
    )
    .await;

    // A failed runtime load writes only runtime status; the next successful
    // load heals it without requiring a reboot or rewriting import history.
    assert!(
        smtp::load_with_key(store.pool(), Some(&smtp_key(0x61)))
            .await
            .is_err()
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_KEY_ERROR),
    )
    .await;
    assert_eq!(
        smtp::load_with_key(store.pool(), Some(&smtp_key(0x62)))
            .await
            .unwrap(),
        Some(replacement.clone())
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_VERIFIED),
    )
    .await;
    drop(store);

    let (store, _cfg, manager) = boot(&db, raw(ValueKind::Nil)).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_VERIFIED),
    )
    .await;
    let snapshot = manager.snapshot();
    assert_eq!(snapshot.settings(), Some(&replacement));
    assert!(snapshot.email_delivery_enabled());
    assert_db_and_wal_lack(&db, &[ORIGINAL_SECRET, NEW_SECRET]);
    drop(store);

    // The old key is now wrong for the replacement. Clear operations remain
    // available and never require that old key or erase import history.
    env.use_key(&old_key_path);
    let (store, _cfg, manager) = boot(&db, raw(ValueKind::Boolean(false))).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_KEY_ERROR),
    )
    .await;
    assert!(!manager.snapshot().is_configured());
    assert!(smtp::clear_auth(store.pool()).await.unwrap());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    let cleared = smtp::load_with_key(store.pool(), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cleared.host(), "new.example.com");
    assert_eq!(cleared.username(), None);
    assert_eq!(cleared.password(), None);
    assert!(!cleared.delivery_verified());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;

    assert!(smtp::clear(store.pool()).await.unwrap());
    assert!(smtp::admin_view(store.pool()).await.unwrap().is_none());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    drop(store);

    // A later boot cannot reimport legacy values or resurrect stale runtime
    // health after clear; both status lifecycles remain independent.
    let (store, _cfg, manager) = boot(
        &db,
        valid_legacy("reimport.example.com", 587, "reimport@example.com", None),
    )
    .await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(settings_count(&store).await, 0);
    assert!(!manager.snapshot().is_configured());
    assert_db_and_wal_lack(&db, &[ORIGINAL_SECRET, NEW_SECRET]);
}

#[tokio::test]
async fn commit_before_manager_swap_is_reloaded_on_next_boot() {
    let _lock = ENV_LOCK.lock().await;
    let env = EnvGuard::isolated();
    let dir = TestDir::new("commit-reload");
    let key_path = write_key(&dir, "smtp.key", 0x71);
    env.use_key(&key_path);
    let db = dir.join("bookie.db");
    let expected = auth_settings(
        "committed.example.com",
        "committed@example.com",
        SECRET,
        false,
    );

    // Simulate the crash window: the settings+marker transaction committed,
    // but no manager existed and therefore no RAM swap occurred.
    let store = Store::connect(&db).await.unwrap();
    assert_eq!(
        smtp::import_with_key(store.pool(), &expected, Some(&smtp_key(0x71)))
            .await
            .unwrap(),
        ImportOutcome::Imported
    );
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    drop(store);

    let (store, _cfg, manager) = boot(&db, raw(ValueKind::Boolean(true))).await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    let snapshot = manager.snapshot();
    assert_eq!(snapshot.settings(), Some(&expected));
    assert!(!snapshot.email_delivery_enabled());
    let (verified,): (bool,) =
        sqlx::query_as("SELECT delivery_verified FROM smtp_settings WHERE id = 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(!verified);
    assert_db_and_wal_lack(&db, &[SECRET]);
}

#[tokio::test]
async fn invalid_runtime_load_preserves_history_and_success_heals() {
    let store = Store::connect_memory().await.unwrap();
    sqlx::query(
        "INSERT INTO smtp_settings (id, host, port, sender, delivery_verified) \
         VALUES (1, 'smtp.example.com', 587, 'not-an-email', 0)",
    )
    .execute(store.pool())
    .await
    .unwrap();
    models::meta_set(store.pool(), smtp::SMTP_IMPORT_MARKER, "1")
        .await
        .unwrap();
    models::meta_set(
        store.pool(),
        smtp::SMTP_IMPORT_STATUS_KEY,
        smtp::SMTP_STATUS_EXISTING,
    )
    .await
    .unwrap();

    assert!(smtp::load_with_key(store.pool(), None).await.is_err());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_EXISTING),
        Some(smtp::SMTP_RUNTIME_INVALID),
    )
    .await;

    sqlx::query(
        "UPDATE smtp_settings SET sender = 'book@example.com', delivery_verified = 1 WHERE id = 1",
    )
    .execute(store.pool())
    .await
    .unwrap();
    let loaded = smtp::load_with_key(store.pool(), None)
        .await
        .unwrap()
        .unwrap();
    assert!(loaded.delivery_verified());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_EXISTING),
        Some(smtp::SMTP_RUNTIME_VERIFIED),
    )
    .await;
}

#[tokio::test]
async fn save_and_clear_update_runtime_without_erasing_import_history() {
    let store = Store::connect_memory().await.unwrap();
    let unverified = no_auth_settings();
    assert_eq!(
        smtp::import_with_key(store.pool(), &unverified, None)
            .await
            .unwrap(),
        ImportOutcome::Imported
    );

    smtp::save_with_key(store.pool(), &unverified, None)
        .await
        .unwrap();
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;

    let verified = SmtpSettings::new(
        "verified.example.com".to_string(),
        587,
        "verified@example.com".to_string(),
        None,
        None,
        false,
        true,
    )
    .unwrap();
    smtp::save_with_key(store.pool(), &verified, None)
        .await
        .unwrap();
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_VERIFIED),
    )
    .await;

    assert!(smtp::clear_auth(store.pool()).await.unwrap());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNVERIFIED),
    )
    .await;
    assert!(smtp::clear(store.pool()).await.unwrap());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
}

#[tokio::test]
async fn absent_clear_auth_is_unconfigured_immediately_and_after_reload() {
    let _lock = ENV_LOCK.lock().await;
    let _env = EnvGuard::isolated();
    let dir = TestDir::new("absent-clear-auth");
    let db = dir.join("bookie.db");
    let store = Store::connect(&db).await.unwrap();
    models::meta_set(store.pool(), smtp::SMTP_IMPORT_MARKER, "1")
        .await
        .unwrap();
    models::meta_set(
        store.pool(),
        smtp::SMTP_IMPORT_STATUS_KEY,
        smtp::SMTP_STATUS_IMPORTED_UNVERIFIED,
    )
    .await
    .unwrap();
    models::meta_set(
        store.pool(),
        smtp::SMTP_RUNTIME_STATUS_KEY,
        smtp::SMTP_RUNTIME_VERIFIED,
    )
    .await
    .unwrap();
    assert_eq!(settings_count(&store).await, 0);

    assert!(!smtp::clear_auth(store.pool()).await.unwrap());
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );

    assert!(
        smtp::load_with_key(store.pool(), None)
            .await
            .unwrap()
            .is_none()
    );
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    drop(store);

    // The preserved marker prevents reimport, and boot agrees with the
    // immediate post-clear-auth state rather than resurrecting stale health.
    let (store, _cfg, manager) = boot(
        &db,
        valid_legacy("reimport.example.com", 587, "reimport@example.com", None),
    )
    .await;
    assert_status_pair(
        &store,
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED),
        Some(smtp::SMTP_RUNTIME_UNCONFIGURED),
    )
    .await;
    assert_eq!(settings_count(&store).await, 0);
    assert!(!manager.snapshot().is_configured());
}

#[tokio::test]
async fn import_settings_status_and_marker_roll_back_together() {
    let store = Store::connect_memory().await.unwrap();
    sqlx::query(
        "CREATE TRIGGER synthetic_fail_smtp_import_marker \
         BEFORE INSERT ON app_meta WHEN NEW.key = 'smtp_legacy_imported' \
         BEGIN SELECT RAISE(ABORT, 'synthetic marker failure'); END",
    )
    .execute(store.pool())
    .await
    .unwrap();

    assert!(
        smtp::import_with_key(store.pool(), &no_auth_settings(), None)
            .await
            .is_err()
    );
    assert_eq!(settings_count(&store).await, 0);
    assert_eq!(meta(&store, smtp::SMTP_IMPORT_MARKER).await, None);
    assert_eq!(meta(&store, smtp::SMTP_IMPORT_STATUS_KEY).await, None);

    sqlx::query("DROP TRIGGER synthetic_fail_smtp_import_marker")
        .execute(store.pool())
        .await
        .unwrap();
    assert_eq!(
        smtp::import_with_key(store.pool(), &no_auth_settings(), None)
            .await
            .unwrap(),
        ImportOutcome::Imported
    );
    assert_eq!(settings_count(&store).await, 1);
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_MARKER).await.as_deref(),
        Some("1")
    );
    assert_eq!(
        meta(&store, smtp::SMTP_IMPORT_STATUS_KEY).await.as_deref(),
        Some(smtp::SMTP_STATUS_IMPORTED_UNVERIFIED)
    );
    let (verified,): (bool,) =
        sqlx::query_as("SELECT delivery_verified FROM smtp_settings WHERE id = 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(!verified);
}
