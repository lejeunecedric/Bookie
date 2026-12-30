//! Dashboard-owned SMTP singleton store (Phase 8 / MAIL-06).
//!
//! Admin reads never select password bytes. Runtime reads decrypt only when
//! a ciphertext exists. Settings mutations and their marker/status writes use
//! `BEGIN IMMEDIATE`. Legacy import history and current runtime health are
//! separate app_meta keys; RAM activation remains a post-commit manager swap.

use sqlx::sqlite::{Sqlite, SqlitePool};
use sqlx::{Connection as _, FromRow, Transaction};

use crate::crypto::{SmtpCryptoError, SmtpKey, decrypt_smtp, encrypt_smtp, load_smtp_key};
use crate::email::settings::{SettingsError, SmtpAdminView, SmtpSettings};
use crate::secrets::SecretString;

use super::{DbError, Result};

pub const SMTP_IMPORT_MARKER: &str = "smtp_legacy_imported";
pub const SMTP_IMPORT_STATUS_KEY: &str = "smtp_import_status";
pub const SMTP_STATUS_EMPTY: &str = "empty";
pub const SMTP_STATUS_IMPORTED_UNVERIFIED: &str = "imported_unverified";
pub const SMTP_STATUS_INVALID: &str = "invalid";
pub const SMTP_STATUS_KEY_ERROR: &str = "key_error";
pub const SMTP_STATUS_EXISTING: &str = "existing";
/// Current runtime health, deliberately separate from legacy import history.
pub const SMTP_RUNTIME_STATUS_KEY: &str = "smtp_runtime_status";
pub const SMTP_RUNTIME_UNCONFIGURED: &str = "unconfigured";
pub const SMTP_RUNTIME_UNVERIFIED: &str = "unverified";
pub const SMTP_RUNTIME_VERIFIED: &str = "verified";
pub const SMTP_RUNTIME_KEY_ERROR: &str = "key_error";
pub const SMTP_RUNTIME_INVALID: &str = "invalid";
const SMTP_IMPORT_MARKER_VALUE: &str = "1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportOutcome {
    Imported,
    MarkedEmpty,
    AlreadyImported,
    ExistingSettings,
}

/// Secret-free admin status projection. Missing and unrecognized database
/// values both become `None`; raw app_meta values never cross this boundary.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SmtpAdminStatus {
    pub import_status: Option<&'static str>,
    pub runtime_status: Option<&'static str>,
}

#[derive(FromRow)]
struct SmtpSettingsRow {
    host: String,
    port: i64,
    sender: String,
    username: Option<String>,
    password_bytes: Option<Vec<u8>>,
    allow_private: bool,
    delivery_verified: bool,
}

#[derive(FromRow)]
struct SmtpAdminRow {
    host: String,
    port: i64,
    sender: String,
    username: Option<String>,
    has_password: bool,
    allow_private: bool,
    delivery_verified: bool,
    updated_at: String,
}

async fn fetch_row(pool: &SqlitePool) -> Result<Option<SmtpSettingsRow>> {
    sqlx::query_as::<_, SmtpSettingsRow>(
        "SELECT host, port, sender, username, password_bytes, allow_private, delivery_verified \
         FROM smtp_settings WHERE id = 1",
    )
    .fetch_optional(pool)
    .await
    .map_err(DbError::from)
}

fn stored_port(value: i64) -> Result<u16> {
    u16::try_from(value)
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| DbError::Settings(SettingsError::InvalidPort))
}

fn settings_from_row(row: SmtpSettingsRow, password: Option<SecretString>) -> Result<SmtpSettings> {
    SmtpSettings::new(
        row.host,
        stored_port(row.port)?,
        row.sender,
        row.username,
        password,
        row.allow_private,
        row.delivery_verified,
    )
    .map_err(DbError::from)
}

fn decrypt_row(row: SmtpSettingsRow, key: Option<&SmtpKey>) -> Result<SmtpSettings> {
    let password = match row.password_bytes.as_deref() {
        Some(blob) => {
            let key = key.ok_or(DbError::SmtpCrypto(SmtpCryptoError::NoKeyProvisioned))?;
            let plaintext = decrypt_smtp(key, blob).map_err(DbError::SmtpCrypto)?;
            let plaintext = String::from_utf8(plaintext)
                .map_err(|_| DbError::Settings(SettingsError::InvalidStoredSettings))?;
            Some(SecretString::new(plaintext))
        }
        None => None,
    };
    settings_from_row(row, password)
}

fn runtime_status_for_settings(settings: &SmtpSettings) -> &'static str {
    if settings.delivery_verified() {
        SMTP_RUNTIME_VERIFIED
    } else {
        SMTP_RUNTIME_UNVERIFIED
    }
}

pub(crate) fn runtime_failure_status(error: &DbError) -> &'static str {
    match error {
        DbError::SmtpCrypto(_) | DbError::SmtpKeyLoad(_) => SMTP_RUNTIME_KEY_ERROR,
        _ => SMTP_RUNTIME_INVALID,
    }
}

fn allowed_import_status(value: &str) -> Option<&'static str> {
    match value {
        SMTP_STATUS_EMPTY => Some(SMTP_STATUS_EMPTY),
        SMTP_STATUS_IMPORTED_UNVERIFIED => Some(SMTP_STATUS_IMPORTED_UNVERIFIED),
        SMTP_STATUS_INVALID => Some(SMTP_STATUS_INVALID),
        SMTP_STATUS_KEY_ERROR => Some(SMTP_STATUS_KEY_ERROR),
        SMTP_STATUS_EXISTING => Some(SMTP_STATUS_EXISTING),
        _ => None,
    }
}

fn allowed_runtime_status(value: &str) -> Option<&'static str> {
    match value {
        SMTP_RUNTIME_UNCONFIGURED => Some(SMTP_RUNTIME_UNCONFIGURED),
        SMTP_RUNTIME_UNVERIFIED => Some(SMTP_RUNTIME_UNVERIFIED),
        SMTP_RUNTIME_VERIFIED => Some(SMTP_RUNTIME_VERIFIED),
        SMTP_RUNTIME_KEY_ERROR => Some(SMTP_RUNTIME_KEY_ERROR),
        SMTP_RUNTIME_INVALID => Some(SMTP_RUNTIME_INVALID),
        _ => None,
    }
}

/// Record only a static runtime-health value. Import history is never read or
/// written on this path.
pub(crate) async fn record_runtime_status(pool: &SqlitePool, status: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO app_meta (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SMTP_RUNTIME_STATUS_KEY)
    .bind(status)
    .execute(pool)
    .await
    .map_err(DbError::from)?;
    Ok(())
}

async fn record_load_result(pool: &SqlitePool, result: &Result<Option<SmtpSettings>>) {
    let status = match result {
        Ok(None) => SMTP_RUNTIME_UNCONFIGURED,
        Ok(Some(settings)) => runtime_status_for_settings(settings),
        Err(error) => runtime_failure_status(error),
    };
    // Status persistence is best-effort so a meta write problem cannot turn a
    // successful credential load into a different runtime outcome.
    if record_runtime_status(pool, status).await.is_err() {
        tracing::warn!(status, "could not record sanitized smtp runtime status");
    }
}

async fn load_inner(pool: &SqlitePool) -> Result<Option<SmtpSettings>> {
    let Some(row) = fetch_row(pool).await? else {
        return Ok(None);
    };
    if row.password_bytes.is_none() {
        return settings_from_row(row, None).map(Some);
    }
    let key = load_smtp_key().map_err(DbError::SmtpKeyLoad)?;
    decrypt_row(row, key.as_ref()).map(Some)
}

/// Load and decrypt the runtime snapshot, then heal or record runtime health.
/// No-auth rows do not load or require a key. Unverified rows are returned
/// with their flag intact; the outbox gate keeps their email rows pending.
pub async fn load(pool: &SqlitePool) -> Result<Option<SmtpSettings>> {
    let result = load_inner(pool).await;
    record_load_result(pool, &result).await;
    result
}

async fn load_with_key_inner(
    pool: &SqlitePool,
    key: Option<&SmtpKey>,
) -> Result<Option<SmtpSettings>> {
    let Some(row) = fetch_row(pool).await? else {
        return Ok(None);
    };
    decrypt_row(row, key).map(Some)
}

/// Injectable runtime load for deterministic synthetic-key tests. It follows
/// the same runtime-status lifecycle as the provisioned-key loader.
pub async fn load_with_key(
    pool: &SqlitePool,
    key: Option<&SmtpKey>,
) -> Result<Option<SmtpSettings>> {
    let result = load_with_key_inner(pool, key).await;
    record_load_result(pool, &result).await;
    result
}

/// Admin projection: the SQL statement does not select `password_bytes`.
pub async fn admin_view(pool: &SqlitePool) -> Result<Option<SmtpAdminView>> {
    let row = sqlx::query_as::<_, SmtpAdminRow>(
        "SELECT host, port, sender, username, \
                password_bytes IS NOT NULL AS has_password, \
                allow_private, delivery_verified, updated_at \
         FROM smtp_settings WHERE id = 1",
    )
    .fetch_optional(pool)
    .await
    .map_err(DbError::from)?;
    row.map(|row| {
        Ok(SmtpAdminView {
            host: row.host,
            port: stored_port(row.port)?,
            sender: row.sender,
            username: row.username,
            has_password: row.has_password,
            allow_private: row.allow_private,
            delivery_verified: row.delivery_verified,
            updated_at: row.updated_at,
        })
    })
    .transpose()
}

/// Read only the two public status keys for GET /admin/smtp. Each value is
/// matched against a fixed allowlist and replaced by a static known code, so
/// missing, malformed or unexpectedly sensitive app_meta content is not
/// returned to the HTTP layer. This read does not decrypt or select settings.
pub async fn admin_status(pool: &SqlitePool) -> Result<SmtpAdminStatus> {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT key, value FROM app_meta WHERE key IN (?, ?)",
    )
    .bind(SMTP_IMPORT_STATUS_KEY)
    .bind(SMTP_RUNTIME_STATUS_KEY)
    .fetch_all(pool)
    .await
    .map_err(DbError::from)?;

    let mut status = SmtpAdminStatus::default();
    for (key, value) in rows {
        if key == SMTP_IMPORT_STATUS_KEY {
            status.import_status = allowed_import_status(&value);
        } else if key == SMTP_RUNTIME_STATUS_KEY {
            status.runtime_status = allowed_runtime_status(&value);
        }
    }
    Ok(status)
}

async fn set_marker_in_tx(tx: &mut Transaction<'_, Sqlite>) -> Result<()> {
    sqlx::query(
        "INSERT INTO app_meta (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SMTP_IMPORT_MARKER)
    .bind(SMTP_IMPORT_MARKER_VALUE)
    .execute(&mut **tx)
    .await
    .map_err(DbError::from)?;
    Ok(())
}

async fn set_import_status_in_tx(tx: &mut Transaction<'_, Sqlite>, status: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO app_meta (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SMTP_IMPORT_STATUS_KEY)
    .bind(status)
    .execute(&mut **tx)
    .await
    .map_err(DbError::from)?;
    Ok(())
}

async fn set_runtime_status_in_tx(tx: &mut Transaction<'_, Sqlite>, status: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO app_meta (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SMTP_RUNTIME_STATUS_KEY)
    .bind(status)
    .execute(&mut **tx)
    .await
    .map_err(DbError::from)?;
    Ok(())
}

fn encrypt_password(settings: &SmtpSettings, key: Option<&SmtpKey>) -> Result<Option<Vec<u8>>> {
    settings
        .password()
        .map(|password| -> Result<Vec<u8>> {
            let key = key.ok_or(DbError::SmtpCrypto(SmtpCryptoError::NoKeyProvisioned))?;
            Ok(encrypt_smtp(key, password.expose().as_bytes()))
        })
        .transpose()
}

async fn save_encrypted(
    pool: &SqlitePool,
    settings: &SmtpSettings,
    password_bytes: Option<Vec<u8>>,
) -> Result<()> {
    let mut conn = pool.acquire().await.map_err(DbError::from)?;
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(DbError::from)?;
    sqlx::query(
        "INSERT INTO smtp_settings (\
            id, host, port, sender, username, password_bytes, allow_private, \
            delivery_verified, updated_at\
         ) VALUES (1, ?, ?, ?, ?, ?, ?, ?, datetime('now')) \
         ON CONFLICT(id) DO UPDATE SET \
            host = excluded.host, port = excluded.port, sender = excluded.sender, \
            username = excluded.username, password_bytes = excluded.password_bytes, \
            allow_private = excluded.allow_private, \
            delivery_verified = excluded.delivery_verified, \
            updated_at = excluded.updated_at",
    )
    .bind(settings.host())
    .bind(i64::from(settings.port()))
    .bind(settings.sender())
    .bind(settings.username())
    .bind(password_bytes)
    .bind(settings.allow_private())
    .bind(settings.delivery_verified())
    .execute(&mut *tx)
    .await
    .map_err(DbError::from)?;
    set_marker_in_tx(&mut tx).await?;
    set_runtime_status_in_tx(&mut tx, runtime_status_for_settings(settings)).await?;
    tx.commit().await.map_err(DbError::from)
}

/// A fully encrypted settings write, prepared without any database I/O.
///
/// The admin test-save path constructs this before sending its candidate
/// message. Consequently a missing or invalid key refuses a new ciphertext
/// before any network operation. Fields stay private so callers cannot turn
/// this into a plaintext or partially prepared write.
pub(crate) struct PreparedSmtpSave {
    settings: SmtpSettings,
    password_bytes: Option<Vec<u8>>,
}

impl PreparedSmtpSave {
    /// Encrypt with the provisioned SMTP key when authentication is present.
    /// No-auth preparation deliberately never loads a key.
    pub(crate) fn new(settings: &SmtpSettings) -> Result<Self> {
        if settings.password().is_some() {
            let key = load_smtp_key().map_err(DbError::SmtpKeyLoad)?;
            Self::with_key(settings, key.as_ref())
        } else {
            Self::with_key(settings, None)
        }
    }

    fn with_key(settings: &SmtpSettings, key: Option<&SmtpKey>) -> Result<Self> {
        Ok(Self {
            settings: settings.clone(),
            password_bytes: encrypt_password(settings, key)?,
        })
    }
}

/// Persist an already prepared ciphertext, settings, marker and runtime health
/// in the existing BEGIN IMMEDIATE transaction. Import history is untouched.
pub(crate) async fn save_prepared(pool: &SqlitePool, prepared: PreparedSmtpSave) -> Result<()> {
    save_encrypted(pool, &prepared.settings, prepared.password_bytes).await
}

/// Encrypt if needed, then save settings, marker and runtime health atomically.
/// Import history is untouched. A no-auth write does not touch key provisioning.
pub async fn save(pool: &SqlitePool, settings: &SmtpSettings) -> Result<()> {
    let prepared = PreparedSmtpSave::new(settings)?;
    save_prepared(pool, prepared).await
}

/// Injectable save for synthetic-key tests and explicit boot wiring.
pub async fn save_with_key(
    pool: &SqlitePool,
    settings: &SmtpSettings,
    key: Option<&SmtpKey>,
) -> Result<()> {
    let prepared = PreparedSmtpSave::with_key(settings, key)?;
    save_prepared(pool, prepared).await
}

#[derive(Clone, Copy)]
enum ImportKey<'a> {
    /// Load the dedicated key only if the write lock proves that a new
    /// ciphertext is actually needed.
    Load,
    Provided(Option<&'a SmtpKey>),
}

enum ImportWrite<'a> {
    Empty,
    Settings(&'a SmtpSettings, ImportKey<'a>),
}

async fn import_state(tx: &mut Transaction<'_, Sqlite>) -> Result<(bool, bool)> {
    let marker: Option<(String,)> = sqlx::query_as("SELECT value FROM app_meta WHERE key = ?")
        .bind(SMTP_IMPORT_MARKER)
        .fetch_optional(&mut **tx)
        .await
        .map_err(DbError::from)?;
    let (existing,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM smtp_settings WHERE id = 1")
        .fetch_one(&mut **tx)
        .await
        .map_err(DbError::from)?;
    Ok((marker.is_some(), existing != 0))
}

/// Marker-first boot preflight. An admin row without a marker is preserved
/// and marked before legacy parsing or key loading; no marker/row means the
/// caller may parse and attempt the import, whose write path rechecks both.
pub(crate) async fn legacy_import_should_skip(pool: &SqlitePool) -> Result<bool> {
    let mut conn = pool.acquire().await.map_err(DbError::from)?;
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(DbError::from)?;
    let (marker, existing) = import_state(&mut tx).await?;
    if marker {
        tx.commit().await.map_err(DbError::from)?;
        return Ok(true);
    }
    if existing {
        set_marker_in_tx(&mut tx).await?;
        set_import_status_in_tx(&mut tx, SMTP_STATUS_EXISTING).await?;
        tx.commit().await.map_err(DbError::from)?;
        return Ok(true);
    }
    tx.commit().await.map_err(DbError::from)?;
    Ok(false)
}

/// One-time legacy import. The marker and the singleton are rechecked under
/// the write lock so a concurrent admin activation is never overwritten.
async fn import_write(pool: &SqlitePool, write: ImportWrite<'_>) -> Result<ImportOutcome> {
    let mut conn = pool.acquire().await.map_err(DbError::from)?;
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(DbError::from)?;
    let (marker, existing) = import_state(&mut tx).await?;
    if marker {
        tx.commit().await.map_err(DbError::from)?;
        return Ok(ImportOutcome::AlreadyImported);
    }
    if existing {
        set_marker_in_tx(&mut tx).await?;
        set_import_status_in_tx(&mut tx, SMTP_STATUS_EXISTING).await?;
        tx.commit().await.map_err(DbError::from)?;
        return Ok(ImportOutcome::ExistingSettings);
    }

    let outcome = match write {
        ImportWrite::Empty => {
            set_import_status_in_tx(&mut tx, SMTP_STATUS_EMPTY).await?;
            ImportOutcome::MarkedEmpty
        }
        ImportWrite::Settings(settings, key_source) => {
            // Existing/marker checks above deliberately precede key loading
            // and encryption: preserving an admin row needs no legacy key.
            let loaded_key = match key_source {
                ImportKey::Load if settings.password().is_some() => {
                    load_smtp_key().map_err(DbError::SmtpKeyLoad)?
                }
                _ => None,
            };
            let key = match key_source {
                ImportKey::Load => loaded_key.as_ref(),
                ImportKey::Provided(key) => key,
            };
            let password_bytes = encrypt_password(settings, key)?;
            sqlx::query(
                "INSERT INTO smtp_settings (\
                    id, host, port, sender, username, password_bytes, allow_private, \
                    delivery_verified, updated_at\
                 ) VALUES (1, ?, ?, ?, ?, ?, ?, 0, datetime('now'))",
            )
            .bind(settings.host())
            .bind(i64::from(settings.port()))
            .bind(settings.sender())
            .bind(settings.username())
            .bind(password_bytes)
            .bind(settings.allow_private())
            .execute(&mut *tx)
            .await
            .map_err(DbError::from)?;
            set_import_status_in_tx(&mut tx, SMTP_STATUS_IMPORTED_UNVERIFIED).await?;
            ImportOutcome::Imported
        }
    };
    set_marker_in_tx(&mut tx).await?;
    tx.commit().await.map_err(DbError::from)?;
    Ok(outcome)
}

/// Import valid legacy settings without sending and always unverified.
pub async fn import(pool: &SqlitePool, settings: &SmtpSettings) -> Result<ImportOutcome> {
    import_write(pool, ImportWrite::Settings(settings, ImportKey::Load)).await
}

/// Injectable one-time import for synthetic-key tests and crash-reload proof.
pub async fn import_with_key(
    pool: &SqlitePool,
    settings: &SmtpSettings,
    key: Option<&SmtpKey>,
) -> Result<ImportOutcome> {
    import_write(
        pool,
        ImportWrite::Settings(settings, ImportKey::Provided(key)),
    )
    .await
}

/// Empty legacy configuration is a marked no-op, never an unconfigured error.
pub async fn mark_empty_import(pool: &SqlitePool) -> Result<ImportOutcome> {
    import_write(pool, ImportWrite::Empty).await
}

/// Record only a static legacy-import history value. If an admin row/marker
/// appeared concurrently, leave it untouched and report that no error was recorded.
pub async fn record_import_status(pool: &SqlitePool, status: &str) -> Result<bool> {
    let mut conn = pool.acquire().await.map_err(DbError::from)?;
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(DbError::from)?;
    let (marker, existing) = import_state(&mut tx).await?;
    if marker || existing {
        tx.commit().await.map_err(DbError::from)?;
        return Ok(false);
    }
    set_import_status_in_tx(&mut tx, status).await?;
    tx.commit().await.map_err(DbError::from)?;
    Ok(true)
}

/// D13 clear-auth: preserve host/port/FROM/allow_private and remove both auth
/// fields. Existing rows become delivery/runtime unverified; an absent singleton
/// stays runtime unconfigured. The marker and import history are preserved, no
/// old key is read, and the return value reports whether a row existed.
pub async fn clear_auth(pool: &SqlitePool) -> Result<bool> {
    let mut conn = pool.acquire().await.map_err(DbError::from)?;
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(DbError::from)?;
    let result = sqlx::query(
        "UPDATE smtp_settings SET \
            username = NULL, password_bytes = NULL, delivery_verified = 0, \
            updated_at = datetime('now') \
         WHERE id = 1",
    )
    .execute(&mut *tx)
    .await
    .map_err(DbError::from)?;
    let existed = result.rows_affected() > 0;
    set_marker_in_tx(&mut tx).await?;
    let runtime_status = if existed {
        SMTP_RUNTIME_UNVERIFIED
    } else {
        SMTP_RUNTIME_UNCONFIGURED
    };
    set_runtime_status_in_tx(&mut tx, runtime_status).await?;
    tx.commit().await.map_err(DbError::from)?;
    Ok(existed)
}

/// D13 clear: delete the singleton, preserve/pose the marker and set runtime
/// status unconfigured in the same transaction. Import history and the outbox
/// are untouched, and no old key is read.
pub async fn clear(pool: &SqlitePool) -> Result<bool> {
    let mut conn = pool.acquire().await.map_err(DbError::from)?;
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(DbError::from)?;
    let result = sqlx::query("DELETE FROM smtp_settings WHERE id = 1")
        .execute(&mut *tx)
        .await
        .map_err(DbError::from)?;
    set_marker_in_tx(&mut tx).await?;
    set_runtime_status_in_tx(&mut tx, SMTP_RUNTIME_UNCONFIGURED).await?;
    tx.commit().await.map_err(DbError::from)?;
    Ok(result.rows_affected() > 0)
}
