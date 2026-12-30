use bookie::crypto::{
    CREDENTIAL_NAME, CaldavKey, SMTP_CREDENTIAL_NAME, SmtpCryptoError, SmtpKey, SmtpKeyLoadError,
    decrypt, decrypt_smtp, decrypt_smtp_stored_from, encrypt, encrypt_smtp,
    encrypt_smtp_stored_from, load_smtp_key_from,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_DIR: AtomicU32 = AtomicU32::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bookie-smtp-crypto-{}-{}-{}",
        tag,
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn smtp_key(byte: u8) -> SmtpKey {
    SmtpKey::from_bytes([byte; 32])
}

fn write_hex(path: &Path, byte: u8) {
    std::fs::write(path, format!("{}\n", format!("{byte:02x}").repeat(32))).unwrap();
}

#[test]
fn smtp_roundtrip_is_fresh_and_domain_separated_from_caldav() {
    let smtp = smtp_key(0x11);
    let caldav = CaldavKey::from_bytes([0x11; 32]);
    let secret = b"synthetic-smtp-password-08-01";

    let first = encrypt_smtp(&smtp, secret);
    let second = encrypt_smtp(&smtp, secret);
    assert_ne!(first, second, "fresh nonce required");
    assert!(!first.windows(secret.len()).any(|window| window == secret));
    assert_eq!(decrypt_smtp(&smtp, &first).unwrap(), secret);
    assert_eq!(decrypt_smtp(&smtp, &second).unwrap(), secret);

    let caldav_blob = encrypt(&caldav, secret);
    assert_eq!(
        decrypt_smtp(&smtp, &caldav_blob),
        Err(SmtpCryptoError::AuthenticationFailed),
        "CalDAV AAD must not decrypt as SMTP"
    );
    assert_eq!(
        decrypt(&caldav, &first),
        Err(bookie::crypto::CryptoError::AuthenticationFailed),
        "SMTP AAD must not decrypt as CalDAV"
    );
}

#[test]
fn smtp_decrypt_fails_closed_for_wrong_key_tampering_and_legacy() {
    let key = smtp_key(0x22);
    let blob = encrypt_smtp(&key, b"synthetic-secret");
    assert_eq!(
        decrypt_smtp(&smtp_key(0x23), &blob),
        Err(SmtpCryptoError::AuthenticationFailed)
    );

    let mut tampered = blob.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert_eq!(
        decrypt_smtp(&key, &tampered),
        Err(SmtpCryptoError::AuthenticationFailed)
    );

    let truncated_ciphertext = &blob[..blob.len() - 1];
    assert_eq!(
        decrypt_smtp(&key, truncated_ciphertext),
        Err(SmtpCryptoError::AuthenticationFailed)
    );

    let structural_minimum = bookie::crypto::MAGIC.len() + 24 + 16;
    let structurally_truncated = &blob[..structural_minimum - 1];
    assert_eq!(
        decrypt_smtp(&key, structurally_truncated),
        Err(SmtpCryptoError::Malformed)
    );
    assert_eq!(
        decrypt_smtp(&key, b"legacy-plaintext"),
        Err(SmtpCryptoError::LegacyPlaintext)
    );
}

#[test]
fn stored_helpers_require_a_key_only_for_ciphertext_operations() {
    let secret = b"synthetic-stored-secret";
    assert_eq!(
        encrypt_smtp_stored_from(Ok(None), secret),
        Err(SmtpCryptoError::NoKeyProvisioned)
    );

    let blob = encrypt_smtp(&smtp_key(0x31), secret);
    assert_eq!(
        decrypt_smtp_stored_from(Ok(None), &blob),
        Err(SmtpCryptoError::NoKeyProvisioned)
    );

    let dir = temp_dir("invalid");
    let path = dir.join("bad-key");
    std::fs::write(&path, b"not-a-key").unwrap();
    let loaded = load_smtp_key_from(Some(path.to_str().unwrap()), None);
    assert!(matches!(
        loaded,
        Err(SmtpKeyLoadError::InvalidFormat { .. })
    ));
    assert_eq!(
        encrypt_smtp_stored_from(loaded, secret),
        Err(SmtpCryptoError::NoKeyProvisioned)
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn smtp_key_loader_is_dedicated_prioritized_and_loud() {
    let dir = temp_dir("loader");
    let credentials = dir.join("credentials");
    std::fs::create_dir_all(&credentials).unwrap();
    write_hex(&credentials.join(SMTP_CREDENTIAL_NAME), 0xAB);
    write_hex(&credentials.join(CREDENTIAL_NAME), 0xCD);

    let loaded = load_smtp_key_from(None, Some(credentials.to_str().unwrap()))
        .unwrap()
        .expect("SMTP credential loads");
    assert_eq!(*loaded.expose(), [0xAB; 32], "must not use CalDAV key");

    let explicit = dir.join("smtp.raw");
    std::fs::write(&explicit, [0xEF; 32]).unwrap();
    let loaded = load_smtp_key_from(
        Some(explicit.to_str().unwrap()),
        Some(credentials.to_str().unwrap()),
    )
    .unwrap()
    .expect("explicit file wins");
    assert_eq!(*loaded.expose(), [0xEF; 32]);

    let loaded = load_smtp_key_from(Some("  "), Some(credentials.to_str().unwrap()))
        .unwrap()
        .expect("blank file falls through");
    assert_eq!(*loaded.expose(), [0xAB; 32]);
    assert!(load_smtp_key_from(None, None).unwrap().is_none());

    let bad = dir.join("bad");
    std::fs::write(&bad, b"not-a-key").unwrap();
    let error = load_smtp_key_from(Some(bad.to_str().unwrap()), None).unwrap_err();
    assert!(matches!(error, SmtpKeyLoadError::InvalidFormat { .. }));
    assert!(!error.to_string().contains("not-a-key"));

    let missing = dir.join("missing");
    assert!(matches!(
        load_smtp_key_from(Some(missing.to_str().unwrap()), None),
        Err(SmtpKeyLoadError::Io { .. })
    ));

    let debug = format!("{:?}", smtp_key(0xAB));
    assert!(debug.contains("***"));
    assert!(!debug.contains("ab"));
    std::fs::remove_dir_all(dir).ok();
}
