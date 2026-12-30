use bookie::crypto::{SmtpCryptoError, SmtpKey};
use bookie::db::{DbError, Store, smtp};
use bookie::email::settings::{SettingsError, SmtpSettings, canonical_sender};
use bookie::secrets::SecretString;
use lettre::message::Mailbox;

fn smtp_key(byte: u8) -> SmtpKey {
    SmtpKey::from_bytes([byte; 32])
}

fn auth_settings(verified: bool) -> SmtpSettings {
    SmtpSettings::new(
        "smtp.example.com".into(),
        587,
        "book@example.com".into(),
        Some("book@example.com".into()),
        Some(SecretString::new("synthetic-smtp-settings-secret".into())),
        true,
        verified,
    )
    .unwrap()
}

fn no_auth_settings() -> SmtpSettings {
    SmtpSettings::new(
        "smtp.example.com".into(),
        587,
        "book@example.com".into(),
        None,
        None,
        true,
        false,
    )
    .unwrap()
}

#[test]
fn sender_and_auth_validation_are_canonical_and_fail_closed() {
    assert_eq!(
        canonical_sender("  book@example.com ").unwrap(),
        "book@example.com"
    );
    assert_eq!(
        canonical_sender("Book <book@example.com>"),
        Err(SettingsError::DisplayNameSender)
    );
    assert_eq!(
        canonical_sender("<book@example.com>"),
        Err(SettingsError::NonCanonicalSender)
    );
    assert_eq!(
        canonical_sender("not-an-email"),
        Err(SettingsError::InvalidSender)
    );

    assert_eq!(
        SmtpSettings::new(
            " ".into(),
            587,
            "book@example.com".into(),
            None,
            None,
            false,
            false,
        ),
        Err(SettingsError::EmptyHost)
    );
    assert_eq!(
        SmtpSettings::new(
            "smtp.example.com".into(),
            0,
            "book@example.com".into(),
            None,
            None,
            false,
            false,
        ),
        Err(SettingsError::InvalidPort)
    );
    assert_eq!(
        SmtpSettings::new(
            "smtp.example.com".into(),
            587,
            "book@example.com".into(),
            Some("user".into()),
            None,
            false,
            false,
        ),
        Err(SettingsError::IncompleteAuth)
    );
    assert_eq!(
        SmtpSettings::new(
            "smtp.example.com".into(),
            587,
            "book@example.com".into(),
            Some(" ".into()),
            Some(SecretString::new("synthetic".into())),
            false,
            false,
        ),
        Err(SettingsError::EmptyUsername)
    );
    assert_eq!(
        SmtpSettings::new(
            "smtp.example.com".into(),
            587,
            "book@example.com".into(),
            Some("user".into()),
            Some(SecretString::new(String::new())),
            false,
            false,
        ),
        Err(SettingsError::EmptyPassword)
    );

    let cleared = auth_settings(true).without_auth();
    assert_eq!(cleared.host(), "smtp.example.com");
    assert_eq!(cleared.port(), 587);
    assert_eq!(cleared.sender(), "book@example.com");
    assert_eq!(cleared.username(), None);
    assert_eq!(cleared.password(), None);
    assert!(cleared.allow_private());
    assert!(!cleared.delivery_verified());
}

#[tokio::test]
async fn accepted_canonical_addr_specs_are_stored_unchanged() {
    let store = Store::connect_memory().await.unwrap();

    for sender in [
        r#""a,b"@example.com"#,
        r#""a@b"@example.com"#,
        "user@[192.0.2.1]",
    ] {
        let Ok(mailbox) = sender.parse::<Mailbox>() else {
            // Do not make this regression test depend on addr-spec forms
            // unsupported by the version of lettre used by the integrator.
            continue;
        };
        if mailbox.name.is_some() || mailbox.email.to_string() != sender {
            continue;
        }

        assert_eq!(canonical_sender(sender).unwrap(), sender);
        let settings = SmtpSettings::new(
            "smtp.example.com".into(),
            587,
            sender.into(),
            None,
            None,
            true,
            false,
        )
        .unwrap();
        smtp::save(store.pool(), &settings).await.unwrap();

        let (stored,): (String,) = sqlx::query_as("SELECT sender FROM smtp_settings WHERE id = 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(stored, sender);
        assert_eq!(
            smtp::load(store.pool()).await.unwrap().unwrap().sender(),
            sender
        );
    }
}

#[tokio::test]
async fn migration_singleton_port_and_auth_constraints_are_enforced() {
    let store = Store::connect_memory().await.unwrap();
    let (migrations,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM _sqlx_migrations")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(migrations, 15);

    sqlx::query(
        "INSERT INTO smtp_settings (id, host, port, sender) \
         VALUES (1, 'smtp.example.com', 587, 'book@example.com')",
    )
    .execute(store.pool())
    .await
    .unwrap();

    let second = sqlx::query(
        "INSERT INTO smtp_settings (id, host, port, sender) \
         VALUES (2, 'other.example.com', 587, 'other@example.com')",
    )
    .execute(store.pool())
    .await;
    assert!(second.is_err(), "singleton CHECK must reject id=2");

    for port in [0, 65_536] {
        let result = sqlx::query("UPDATE smtp_settings SET port = ? WHERE id = 1")
            .bind(port)
            .execute(store.pool())
            .await;
        assert!(result.is_err(), "invalid port {port} must be rejected");
    }

    let half_auth = sqlx::query("UPDATE smtp_settings SET username = 'user' WHERE id = 1")
        .execute(store.pool())
        .await;
    assert!(half_auth.is_err(), "username without password must fail");

    let half_auth = sqlx::query("UPDATE smtp_settings SET password_bytes = x'00' WHERE id = 1")
        .execute(store.pool())
        .await;
    assert!(half_auth.is_err(), "password without username must fail");

    let invalid_private = sqlx::query("UPDATE smtp_settings SET allow_private = 2 WHERE id = 1")
        .execute(store.pool())
        .await;
    assert!(invalid_private.is_err(), "invalid allow_private must fail");
    let invalid_verified =
        sqlx::query("UPDATE smtp_settings SET delivery_verified = 2 WHERE id = 1")
            .execute(store.pool())
            .await;
    assert!(
        invalid_verified.is_err(),
        "invalid delivery_verified must fail"
    );
}

#[tokio::test]
async fn save_load_and_admin_view_are_distinct_and_singleton() {
    let store = Store::connect_memory().await.unwrap();
    let key = smtp_key(0x41);
    let settings = auth_settings(false);
    smtp::save_with_key(store.pool(), &settings, Some(&key))
        .await
        .unwrap();

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM smtp_settings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    let (marker,): (String,) = sqlx::query_as("SELECT value FROM app_meta WHERE key = ?")
        .bind(smtp::SMTP_IMPORT_MARKER)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(marker, "1");

    let view = smtp::admin_view(store.pool())
        .await
        .unwrap()
        .expect("admin view");
    assert_eq!(view.host, "smtp.example.com");
    assert_eq!(view.port, 587);
    assert_eq!(view.sender, "book@example.com");
    assert_eq!(view.username.as_deref(), Some("book@example.com"));
    assert!(view.has_password);
    assert!(view.allow_private);
    assert!(!view.delivery_verified);
    assert!(!view.updated_at.is_empty());
    assert!(!format!("{view:?}").contains("synthetic-smtp-settings-secret"));

    let loaded = smtp::load_with_key(store.pool(), Some(&key))
        .await
        .unwrap()
        .expect("runtime settings");
    assert_eq!(loaded, settings);
    assert!(!format!("{loaded:?}").contains("synthetic-smtp-settings-secret"));

    assert!(matches!(
        smtp::load_with_key(store.pool(), Some(&smtp_key(0x42))).await,
        Err(DbError::SmtpCrypto(SmtpCryptoError::AuthenticationFailed))
    ));
    assert!(
        smtp::admin_view(store.pool()).await.unwrap().is_some(),
        "wrong key must not hide the non-secret admin view"
    );

    let replacement = no_auth_settings();
    smtp::save(store.pool(), &replacement).await.unwrap();
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM smtp_settings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1, "save must upsert the singleton");
    assert_eq!(
        smtp::load(store.pool()).await.unwrap().unwrap(),
        replacement
    );
}

#[tokio::test]
async fn clear_auth_and_clear_need_no_key_and_preserve_marker() {
    let store = Store::connect_memory().await.unwrap();
    let key = smtp_key(0x51);
    smtp::save_with_key(store.pool(), &auth_settings(true), Some(&key))
        .await
        .unwrap();

    assert!(smtp::clear_auth(store.pool()).await.unwrap());
    let cleared = smtp::load_with_key(store.pool(), None)
        .await
        .unwrap()
        .expect("no-auth row remains");
    assert_eq!(cleared, auth_settings(true).without_auth());
    assert!(smtp::admin_view(store.pool()).await.unwrap().is_some());

    assert!(smtp::clear(store.pool()).await.unwrap());
    assert!(smtp::admin_view(store.pool()).await.unwrap().is_none());
    assert!(
        smtp::load_with_key(store.pool(), None)
            .await
            .unwrap()
            .is_none()
    );
    let (marker,): (String,) = sqlx::query_as("SELECT value FROM app_meta WHERE key = ?")
        .bind(smtp::SMTP_IMPORT_MARKER)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(marker, "1");

    assert!(!smtp::clear_auth(store.pool()).await.unwrap());
    assert!(!smtp::clear(store.pool()).await.unwrap());
}

#[tokio::test]
async fn settings_and_marker_roll_back_together_on_transaction_failure() {
    let store = Store::connect_memory().await.unwrap();
    let key = smtp_key(0x61);
    sqlx::query(
        "CREATE TRIGGER synthetic_fail_smtp_marker_insert \
         BEFORE INSERT ON app_meta WHEN NEW.key = 'smtp_legacy_imported' \
         BEGIN SELECT RAISE(ABORT, 'synthetic marker failure'); END",
    )
    .execute(store.pool())
    .await
    .unwrap();

    assert!(
        smtp::save_with_key(store.pool(), &no_auth_settings(), None)
            .await
            .is_err()
    );
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM smtp_settings")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0, "settings write must roll back with marker");
    let (markers,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM app_meta WHERE key = ?")
        .bind(smtp::SMTP_IMPORT_MARKER)
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(markers, 0);

    sqlx::query("DROP TRIGGER synthetic_fail_smtp_marker_insert")
        .execute(store.pool())
        .await
        .unwrap();
    smtp::save_with_key(store.pool(), &auth_settings(true), Some(&key))
        .await
        .unwrap();

    sqlx::query(
        "CREATE TRIGGER synthetic_fail_smtp_marker_update \
         BEFORE UPDATE ON app_meta WHEN NEW.key = 'smtp_legacy_imported' \
         BEGIN SELECT RAISE(ABORT, 'synthetic marker failure'); END",
    )
    .execute(store.pool())
    .await
    .unwrap();
    assert!(smtp::clear_auth(store.pool()).await.is_err());
    assert_eq!(
        smtp::load_with_key(store.pool(), Some(&key))
            .await
            .unwrap()
            .unwrap(),
        auth_settings(true),
        "clear-auth must roll back when its marker write fails"
    );
    assert!(smtp::clear(store.pool()).await.is_err());
    assert!(
        smtp::admin_view(store.pool()).await.unwrap().is_some(),
        "clear must roll back when its marker write fails"
    );
}
