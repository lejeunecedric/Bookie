mod common;

use bookie::crypto::{CaldavKey, SmtpCryptoError, SmtpKey, decrypt, decrypt_smtp};
use bookie::db::{DbError, Store, smtp};
use bookie::email::settings::SmtpSettings;
use bookie::secrets::SecretString;

const SECRET: &str = "synthetic-only-smtp-password-08-02-9f27c1";

fn settings() -> SmtpSettings {
    SmtpSettings::new(
        "smtp.example.com".into(),
        587,
        "book@example.com".into(),
        Some("fixture-user".into()),
        Some(SecretString::new(SECRET.into())),
        false,
        true,
    )
    .unwrap()
}

#[tokio::test]
async fn smtp_password_is_absent_from_sqlite_wal_admin_and_runtime_debug() {
    let dir = common::temp_dir("smtp-at-rest");
    let db = dir.join("bookie.db");
    let store = Store::connect(&db).await.unwrap();
    let key = SmtpKey::from_bytes([0x72; 32]);
    smtp::save_with_key(store.pool(), &settings(), Some(&key))
        .await
        .unwrap();

    let (blob,): (Vec<u8>,) =
        sqlx::query_as("SELECT password_bytes FROM smtp_settings WHERE id = 1")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_ne!(blob, SECRET.as_bytes());
    assert!(bookie::crypto::is_encrypted_blob(&blob));
    assert_eq!(decrypt_smtp(&key, &blob).unwrap(), SECRET.as_bytes());
    assert_eq!(
        decrypt(&CaldavKey::from_bytes([0x72; 32]), &blob),
        Err(bookie::crypto::CryptoError::AuthenticationFailed),
        "SMTP ciphertext must not be replayable through the CalDAV AAD"
    );

    let wal = dir.join("bookie.db-wal");
    assert!(wal.exists(), "WAL required to validate this test");
    for path in [&db, &wal] {
        let bytes = std::fs::read(path).unwrap();
        assert!(
            !bytes
                .windows(SECRET.len())
                .any(|window| window == SECRET.as_bytes()),
            "plaintext found in {}",
            path.display()
        );
    }

    let view = smtp::admin_view(store.pool()).await.unwrap().unwrap();
    let loaded = smtp::load_with_key(store.pool(), Some(&key))
        .await
        .unwrap()
        .unwrap();
    for debug in [format!("{view:?}"), format!("{loaded:?}")] {
        assert!(!debug.contains(SECRET), "Debug leaked SMTP password");
    }

    assert!(matches!(
        smtp::load_with_key(store.pool(), Some(&SmtpKey::from_bytes([0x73; 32]))).await,
        Err(DbError::SmtpCrypto(SmtpCryptoError::AuthenticationFailed))
    ));
    assert!(
        smtp::clear_auth(store.pool()).await.unwrap(),
        "clear-auth must remain available with the wrong/old key"
    );
    let cleared = smtp::load_with_key(store.pool(), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cleared.username(), None);
    assert_eq!(cleared.password(), None);
    assert!(!cleared.delivery_verified());

    drop(store);
    std::fs::remove_dir_all(dir).ok();
}
