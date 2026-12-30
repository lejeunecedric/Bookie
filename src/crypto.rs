//! Authenticated encryption at rest for stored CalDAV credentials
//! (SEC-04 / V2-07 — closes the D-11 interim posture that kept
//! `password_bytes` as plaintext bytes in SQLite).
//!
//! Design rules (defensive integration of proven tools only — no
//! hand-rolled crypto, no cryptanalysis):
//!
//! - **AEAD**: RustCrypto's audited `chacha20poly1305` crate,
//!   XChaCha20-Poly1305 (192-bit random nonce per message, 128-bit
//!   authentication tag). Pure Rust — musl-static safe.
//! - **Key is external**: never in the DB, never in the config file.
//!   Loaded from `BOOKIE_CALDAV_KEY_FILE` (a root-protected file,
//!   0600) or from a systemd credential (`LoadCredential=bookie-caldav-key:…`,
//!   read under `$CREDENTIALS_DIRECTORY`). Key file format: 32 raw bytes
//!   or 64 hex chars (`openssl rand -hex 32`).
//! - **Blob format**: `MAGIC || nonce(24) || ciphertext+tag`. The magic
//!   prefix is what lets the read path distinguish current ciphertext
//!   from LEGACY PLAINTEXT rows: anything without the prefix is refused
//!   (fail closed), never silently treated as a plaintext password.
//! - **Fail closed**: a missing key, a legacy blob, a tampered blob or a
//!   wrong key all produce errors — never a fallback to plaintext.
//! - **No secrets in logs**: `CaldavKey`'s `Debug` is redacted, error
//!   `Display`s are static text, and no function here logs key material
//!   or plaintext.

use std::path::Path;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::Rng;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Environment variable naming a root-protected key file (explicit
/// operator choice; wins over the systemd credential directory).
pub const KEY_FILE_ENV: &str = "BOOKIE_CALDAV_KEY_FILE";

/// systemd credential name read under `$CREDENTIALS_DIRECTORY`
/// (`LoadCredential=bookie-caldav-key:/root-protected/path`).
pub const CREDENTIAL_NAME: &str = "bookie-caldav-key";

/// Environment variable systemd sets to the credential directory.
const CREDENTIALS_DIRECTORY_ENV: &str = "CREDENTIALS_DIRECTORY";

/// Blob prefix marking CURRENT authenticated-ciphertext format.
/// Anything lacking this prefix is a legacy plaintext row (or garbage)
/// and is refused at the read path — never silently decrypted-as-plaintext.
pub const MAGIC: &[u8] = b"BKENC1";

/// XChaCha20 nonce length (192 bits).
const NONCE_LEN: usize = 24;

/// Poly1305 authentication tag length (128 bits).
const TAG_LEN: usize = 16;

/// Domain-separation AAD: a blob minted for one purpose can never be
/// replayed as another.
const AAD: &[u8] = b"bookie-caldav-password-v1";

/// The external encryption key (256 bits). `Debug` is redacted and the
/// bytes are zeroized on drop; the only read access is the named
/// [`CaldavKey::expose`] (mirroring `SecretString`'s discipline).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct CaldavKey([u8; 32]);

impl CaldavKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Deliberate, named access — the only way to read the key bytes.
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for CaldavKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CaldavKey(***)")
    }
}

/// Why a stored blob could not be decrypted. `Display` is static
/// sanitized text — never key material, never plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CryptoError {
    /// No magic prefix: a pre-encryption (legacy plaintext) row. Refused,
    /// never returned as a password. Migration: re-enter the password via
    /// the admin form, or let the config seed re-write it encrypted.
    #[error(
        "stored credential is legacy plaintext (pre-encryption) — refused; re-enter it via the admin form or the config seed"
    )]
    LegacyPlaintext,
    /// Magic present but the blob is too short to hold nonce + tag.
    #[error("stored credential blob is malformed (truncated)")]
    Malformed,
    /// AEAD open failed: tampered ciphertext/nonce, or the wrong key.
    #[error("stored credential failed authentication (tampered or wrong key)")]
    AuthenticationFailed,
    /// No encryption key is provisioned (neither `BOOKIE_CALDAV_KEY_FILE`
    /// nor a systemd credential). Fail closed: the stored blob is never
    /// treated as plaintext, and plaintext is never stored.
    #[error(
        "no caldav encryption key provisioned — set BOOKIE_CALDAV_KEY_FILE or a systemd bookie-caldav-key credential"
    )]
    NoKeyProvisioned,
}

/// Why the external key could not be loaded. `Display` names the path
/// (not a secret) but never key material.
#[derive(Debug, Error)]
pub enum KeyLoadError {
    #[error("caldav key file {path} is unreadable: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("caldav key file {path} has an invalid format (want 32 raw bytes or 64 hex chars)")]
    InvalidFormat { path: String },
}

/// Load the external CalDAV key, if one is provisioned.
///
/// Priority: `BOOKIE_CALDAV_KEY_FILE` (explicit) → systemd credential
/// `$CREDENTIALS_DIRECTORY/bookie-caldav-key` → `Ok(None)` (not
/// provisioned). A present-but-unreadable or malformed key file is an
/// ERROR (fail closed, loud), never silently `None`.
///
/// The environment read is delegated to the private `load_caldav_key_from`
/// so tests can exercise every path with synthetic files without mutating
/// the process-global environment.
pub fn load_caldav_key() -> Result<Option<CaldavKey>, KeyLoadError> {
    let key_file = std::env::var(KEY_FILE_ENV).ok();
    let cred_dir = std::env::var(CREDENTIALS_DIRECTORY_ENV).ok();
    load_caldav_key_from(key_file.as_deref(), cred_dir.as_deref())
}

/// Parameterized core of [`load_caldav_key`]: identical priority, paths
/// and errors, but the provisioning sources are passed as arguments
/// (`None` = the corresponding env var is unset or non-UTF-8).
fn load_caldav_key_from(
    key_file: Option<&str>,
    cred_dir: Option<&str>,
) -> Result<Option<CaldavKey>, KeyLoadError> {
    if let Some(path) = key_file {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return read_key_file(Path::new(trimmed)).map(Some);
        }
    }
    if let Some(dir) = cred_dir {
        let candidate = Path::new(dir).join(CREDENTIAL_NAME);
        if candidate.exists() {
            return read_key_file(&candidate).map(Some);
        }
    }
    Ok(None)
}

fn read_key_file(path: &Path) -> Result<CaldavKey, KeyLoadError> {
    let raw = std::fs::read(path).map_err(|source| KeyLoadError::Io {
        path: path.display().to_string(),
        source,
    })?;
    parse_key_bytes(&raw).ok_or_else(|| KeyLoadError::InvalidFormat {
        path: path.display().to_string(),
    })
}

/// Deterministic key-file parsing: exactly 32 raw bytes, or 64 hex chars
/// (surrounding whitespace tolerated). Anything else is rejected.
fn parse_key_bytes(raw: &[u8]) -> Option<CaldavKey> {
    if raw.len() == 32 {
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(raw);
        return Some(CaldavKey::from_bytes(bytes));
    }
    let text = std::str::from_utf8(raw).ok()?.trim();
    if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut bytes = [0u8; 32];
        for (i, chunk) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let hi = (chunk[0] as char).to_digit(16)?;
            let lo = (chunk[1] as char).to_digit(16)?;
            bytes[i] = ((hi << 4) | lo) as u8;
        }
        return Some(CaldavKey::from_bytes(bytes));
    }
    None
}

/// True when `blob` carries the current authenticated-ciphertext format
/// (magic prefix present). Pure prefix check: no decrypt, no I/O, no
/// logging. NOT used by the seed path — `seed_caldav_connections`
/// re-encrypts the configured password unconditionally via
/// `encrypt_stored` and upserts it, without inspecting or logging the
/// previous row. Legacy plaintext rows are detected at the read path,
/// where `decrypt` refuses them with [`CryptoError::LegacyPlaintext`];
/// nothing here purges them from SQLite, the WAL, or backups. Currently
/// called only from tests asserting the stored blob format.
pub fn is_encrypted_blob(blob: &[u8]) -> bool {
    blob.starts_with(MAGIC)
}

/// Encrypt `plaintext` under `key`: fresh random 192-bit nonce per call,
/// Poly1305 tag over ciphertext + AAD. Output is `MAGIC || nonce || ct+tag`.
pub fn encrypt(key: &CaldavKey, plaintext: &[u8]) -> Vec<u8> {
    encrypt_with_aad(key.expose(), plaintext, AAD)
}

fn encrypt_with_aad(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> Vec<u8> {
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .expect("credential keys are always exactly 32 bytes");
    let mut nonce = [0u8; NONCE_LEN];
    rand::rng().fill_bytes(&mut nonce);
    let xnonce: XNonce = nonce.into();
    let ciphertext = cipher
        .encrypt(
            &xnonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("AEAD encryption of an in-memory buffer cannot fail");
    let mut blob = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ciphertext.len());
    blob.extend_from_slice(MAGIC);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&ciphertext);
    blob
}

/// Decrypt a blob produced by [`encrypt`]. Fails closed:
/// legacy plaintext (no magic) → [`CryptoError::LegacyPlaintext`],
/// truncated → [`CryptoError::Malformed`], tampered/wrong-key →
/// [`CryptoError::AuthenticationFailed`]. Never returns plaintext for a
/// blob that was not authentically encrypted under this key.
pub fn decrypt(key: &CaldavKey, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
    decrypt_with_aad(key.expose(), blob, AAD)
}

fn decrypt_with_aad(key: &[u8; 32], blob: &[u8], aad: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if !blob.starts_with(MAGIC) {
        return Err(CryptoError::LegacyPlaintext);
    }
    let body = &blob[MAGIC.len()..];
    if body.len() < NONCE_LEN + TAG_LEN {
        return Err(CryptoError::Malformed);
    }
    let (nonce, ciphertext) = body.split_at(NONCE_LEN);
    let nonce_array: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| CryptoError::Malformed)?;
    let xnonce: XNonce = nonce_array.into();
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .expect("credential keys are always exactly 32 bytes");
    cipher
        .decrypt(
            &xnonce,
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| CryptoError::AuthenticationFailed)
}

/// Fail-closed mapping from a key-load result to the key used on the
/// stored-credential path: a provisioned key is returned; anything else
/// (absent, unreadable, malformed) is [`CryptoError::NoKeyProvisioned`] —
/// never a plaintext fallback. Extracted so the failure mapping is
/// testable without touching the process-global environment.
fn provisioned_key(
    loaded: Result<Option<CaldavKey>, KeyLoadError>,
) -> Result<CaldavKey, CryptoError> {
    match loaded {
        Ok(Some(key)) => Ok(key),
        Ok(None) | Err(_) => Err(CryptoError::NoKeyProvisioned),
    }
}

/// Parameterized core of [`encrypt_stored`]: same fail-closed behavior,
/// but the key-load result is passed in (tests drive it with synthetic
/// key files, never the process environment).
fn encrypt_stored_from(
    loaded: Result<Option<CaldavKey>, KeyLoadError>,
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    Ok(encrypt(&provisioned_key(loaded)?, plaintext))
}

/// Load the provisioned key and encrypt `plaintext` for storage at rest.
/// Fail closed: no key provisioned, or an unreadable/malformed key file,
/// produces [`CryptoError::NoKeyProvisioned`] — the plaintext is never
/// returned for storage and there is no fallback.
pub fn encrypt_stored(plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
    encrypt_stored_from(load_caldav_key(), plaintext)
}

/// Parameterized core of [`decrypt_stored`]: same fail-closed behavior,
/// but the key-load result is passed in (tests drive it with synthetic
/// key files, never the process environment).
fn decrypt_stored_from(
    loaded: Result<Option<CaldavKey>, KeyLoadError>,
    blob: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    decrypt(&provisioned_key(loaded)?, blob)
}

/// Load the provisioned key and decrypt a stored blob. Fail closed on
/// every path: no key provisioned, unreadable/malformed key file, legacy
/// plaintext, truncated blob, or tampered ciphertext — all produce errors,
/// never a plaintext fallback.
pub fn decrypt_stored(blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
    decrypt_stored_from(load_caldav_key(), blob)
}

/// Environment variable naming the dedicated SMTP key file.
pub const SMTP_KEY_FILE_ENV: &str = "BOOKIE_SMTP_KEY_FILE";
/// systemd credential name for the dedicated SMTP key.
pub const SMTP_CREDENTIAL_NAME: &str = "bookie-smtp-key";
/// Domain separation for SMTP password blobs.
const SMTP_AAD: &[u8] = b"bookie-smtp-password-v1";

/// Dedicated SMTP key. Kept as a distinct type so CalDAV and SMTP key
/// provisioning cannot be confused at call sites.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SmtpKey([u8; 32]);

impl SmtpKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for SmtpKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SmtpKey(***)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SmtpCryptoError {
    #[error("stored smtp credential is legacy plaintext — refused")]
    LegacyPlaintext,
    #[error("stored smtp credential blob is malformed (truncated)")]
    Malformed,
    #[error("stored smtp credential failed authentication (tampered or wrong key)")]
    AuthenticationFailed,
    #[error(
        "no smtp encryption key provisioned — set BOOKIE_SMTP_KEY_FILE or a systemd bookie-smtp-key credential"
    )]
    NoKeyProvisioned,
}

#[derive(Debug, Error)]
pub enum SmtpKeyLoadError {
    #[error("smtp key file {path} is unreadable: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("smtp key file {path} has an invalid format (want 32 raw bytes or 64 hex chars)")]
    InvalidFormat { path: String },
}

fn read_smtp_key_file(path: &Path) -> Result<SmtpKey, SmtpKeyLoadError> {
    let raw = std::fs::read(path).map_err(|source| SmtpKeyLoadError::Io {
        path: path.display().to_string(),
        source,
    })?;
    parse_key_bytes(&raw)
        .map(|key| SmtpKey::from_bytes(*key.expose()))
        .ok_or_else(|| SmtpKeyLoadError::InvalidFormat {
            path: path.display().to_string(),
        })
}

/// Load the dedicated SMTP key, if provisioned. Explicit file wins over the
/// systemd credential directory; a blank file value falls through.
pub fn load_smtp_key() -> Result<Option<SmtpKey>, SmtpKeyLoadError> {
    let key_file = std::env::var(SMTP_KEY_FILE_ENV).ok();
    let cred_dir = std::env::var(CREDENTIALS_DIRECTORY_ENV).ok();
    load_smtp_key_from(key_file.as_deref(), cred_dir.as_deref())
}

/// Parameterized SMTP key loader for tests and injected boot sequences.
pub fn load_smtp_key_from(
    key_file: Option<&str>,
    credentials_directory: Option<&str>,
) -> Result<Option<SmtpKey>, SmtpKeyLoadError> {
    if let Some(path) = key_file {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return read_smtp_key_file(Path::new(trimmed)).map(Some);
        }
    }
    if let Some(dir) = credentials_directory {
        let candidate = Path::new(dir).join(SMTP_CREDENTIAL_NAME);
        if candidate.exists() {
            return read_smtp_key_file(&candidate).map(Some);
        }
    }
    Ok(None)
}

/// Encrypt an SMTP password with the dedicated SMTP AAD.
pub fn encrypt_smtp(key: &SmtpKey, plaintext: &[u8]) -> Vec<u8> {
    encrypt_with_aad(key.expose(), plaintext, SMTP_AAD)
}

fn map_smtp_crypto(error: CryptoError) -> SmtpCryptoError {
    match error {
        CryptoError::LegacyPlaintext => SmtpCryptoError::LegacyPlaintext,
        CryptoError::Malformed => SmtpCryptoError::Malformed,
        CryptoError::AuthenticationFailed => SmtpCryptoError::AuthenticationFailed,
        CryptoError::NoKeyProvisioned => SmtpCryptoError::NoKeyProvisioned,
    }
}

/// Decrypt an SMTP password, failing closed on legacy, malformed or
/// unauthentic blobs. CalDAV and SMTP AADs are not interchangeable.
pub fn decrypt_smtp(key: &SmtpKey, blob: &[u8]) -> Result<Vec<u8>, SmtpCryptoError> {
    decrypt_with_aad(key.expose(), blob, SMTP_AAD).map_err(map_smtp_crypto)
}

fn provisioned_smtp_key(
    loaded: Result<Option<SmtpKey>, SmtpKeyLoadError>,
) -> Result<SmtpKey, SmtpCryptoError> {
    match loaded {
        Ok(Some(key)) => Ok(key),
        Ok(None) | Err(_) => Err(SmtpCryptoError::NoKeyProvisioned),
    }
}

/// Injectable stored-encryption path. Only ciphertext creation requires a
/// key; callers remain free to clear credentials or write no-auth settings.
pub fn encrypt_smtp_stored_from(
    loaded: Result<Option<SmtpKey>, SmtpKeyLoadError>,
    plaintext: &[u8],
) -> Result<Vec<u8>, SmtpCryptoError> {
    Ok(encrypt_smtp(&provisioned_smtp_key(loaded)?, plaintext))
}

pub fn encrypt_smtp_stored(plaintext: &[u8]) -> Result<Vec<u8>, SmtpCryptoError> {
    encrypt_smtp_stored_from(load_smtp_key(), plaintext)
}

/// Injectable stored-decryption path with the same fail-closed behavior.
pub fn decrypt_smtp_stored_from(
    loaded: Result<Option<SmtpKey>, SmtpKeyLoadError>,
    blob: &[u8],
) -> Result<Vec<u8>, SmtpCryptoError> {
    decrypt_smtp(&provisioned_smtp_key(loaded)?, blob)
}

pub fn decrypt_smtp_stored(blob: &[u8]) -> Result<Vec<u8>, SmtpCryptoError> {
    decrypt_smtp_stored_from(load_smtp_key(), blob)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> CaldavKey {
        CaldavKey::from_bytes(*b"0123456789abcdef0123456789abcdef")
    }

    fn other_key() -> CaldavKey {
        CaldavKey::from_bytes(*b"fedcba9876543210fedcba9876543210")
    }

    #[test]
    fn roundtrip_and_ciphertext_hides_plaintext() {
        let key = test_key();
        let secret = b"fixture-caldav-password";
        let blob = encrypt(&key, secret);
        assert!(is_encrypted_blob(&blob));
        assert!(!blob.windows(secret.len()).any(|w| w == secret));
        assert_eq!(decrypt(&key, &blob).unwrap(), secret);
    }

    #[test]
    fn fresh_nonce_per_encryption() {
        let key = test_key();
        let a = encrypt(&key, b"same-password");
        let b = encrypt(&key, b"same-password");
        assert_ne!(a, b, "two encryptions must differ (random nonce)");
        // …and both still decrypt to the same plaintext.
        assert_eq!(decrypt(&key, &a).unwrap(), b"same-password");
        assert_eq!(decrypt(&key, &b).unwrap(), b"same-password");
        // The nonce region itself differs.
        assert_ne!(
            &a[MAGIC.len()..MAGIC.len() + NONCE_LEN],
            &b[MAGIC.len()..MAGIC.len() + NONCE_LEN]
        );
    }

    #[test]
    fn empty_plaintext_roundtrips() {
        let key = test_key();
        let blob = encrypt(&key, b"");
        assert_eq!(decrypt(&key, &blob).unwrap(), b"");
    }

    #[test]
    fn wrong_key_fails_authentication() {
        let blob = encrypt(&test_key(), b"secret");
        assert_eq!(
            decrypt(&other_key(), &blob),
            Err(CryptoError::AuthenticationFailed)
        );
    }

    #[test]
    fn tampered_ciphertext_fails_authentication() {
        let key = test_key();
        let mut blob = encrypt(&key, b"secret");
        let last = blob.len() - 1;
        blob[last] ^= 0x01;
        assert_eq!(decrypt(&key, &blob), Err(CryptoError::AuthenticationFailed));
    }

    #[test]
    fn tampered_nonce_fails_authentication() {
        let key = test_key();
        let mut blob = encrypt(&key, b"secret");
        blob[MAGIC.len()] ^= 0x01;
        assert_eq!(decrypt(&key, &blob), Err(CryptoError::AuthenticationFailed));
    }

    #[test]
    fn truncated_blob_is_malformed() {
        let key = test_key();
        let blob = encrypt(&key, b"secret");
        let truncated = &blob[..MAGIC.len() + NONCE_LEN + TAG_LEN - 1];
        assert_eq!(decrypt(&key, truncated), Err(CryptoError::Malformed));
        // Magic alone is malformed too.
        assert_eq!(decrypt(&key, MAGIC), Err(CryptoError::Malformed));
    }

    #[test]
    fn legacy_plaintext_is_refused_not_returned() {
        let key = test_key();
        // A pre-encryption row: raw plaintext bytes, no magic prefix.
        let legacy = b"legacy-plaintext-password".to_vec();
        assert!(!is_encrypted_blob(&legacy));
        assert_eq!(decrypt(&key, &legacy), Err(CryptoError::LegacyPlaintext));
        // Empty legacy row is also not an encrypted blob.
        assert!(!is_encrypted_blob(b""));
    }

    #[test]
    fn debug_and_errors_never_leak_secrets() {
        let key = test_key();
        let dbg = format!("{key:?}");
        assert!(!dbg.contains("0123456789abcdef"));
        assert!(dbg.contains("***"));
        for err in [
            CryptoError::LegacyPlaintext,
            CryptoError::Malformed,
            CryptoError::AuthenticationFailed,
            CryptoError::NoKeyProvisioned,
        ] {
            let msg = err.to_string();
            assert!(!msg.contains("0123456789abcdef"));
            assert!(!msg.contains("secret"));
        }
    }

    #[test]
    fn key_file_parsing_is_deterministic() {
        // 32 raw bytes.
        let raw = [0xAB; 32];
        assert_eq!(parse_key_bytes(&raw).map(|k| *k.expose()), Some(raw));
        // 64 hex chars.
        let hex = "ab".repeat(32);
        assert_eq!(
            parse_key_bytes(hex.as_bytes()).map(|k| *k.expose()),
            Some(raw)
        );
        // 64 hex chars + trailing newline (the `openssl rand -hex 32` shape).
        let hex_nl = format!("{hex}\n");
        assert_eq!(
            parse_key_bytes(hex_nl.as_bytes()).map(|k| *k.expose()),
            Some(raw)
        );
        // Everything else is rejected.
        assert!(parse_key_bytes(b"too short").is_none());
        assert!(parse_key_bytes(&[0u8; 31]).is_none());
        assert!(parse_key_bytes(&[0u8; 33]).is_none());
        assert!(parse_key_bytes(&"zz".repeat(32).into_bytes()).is_none());
        assert!(parse_key_bytes(&[0xFF; 64]).is_none()); // not UTF-8 hex
    }

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bookie-crypto-{}-{}-{}",
            tag,
            std::process::id(),
            {
                use std::sync::atomic::{AtomicU32, Ordering};
                static N: AtomicU32 = AtomicU32::new(0);
                N.fetch_add(1, Ordering::SeqCst)
            }
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Writes a hex fixture key file (the `openssl rand -hex 32` shape:
    /// 64 hex chars + trailing newline) and returns its path.
    fn write_hex_key(dir: &std::path::Path, name: &str, byte: u8) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("{}\n", format!("{byte:02x}").repeat(32))).unwrap();
        path
    }

    // Path, priority and stored-path tests below drive the parameterized
    // cores (`load_caldav_key_from`, `encrypt_stored_from`,
    // `decrypt_stored_from`) with synthetic temp files. No test in this
    // module mutates the process-global environment, so they cannot race
    // with env-mutating tests in other modules (no more ENV_LOCK, no more
    // poisoned mutexes).

    #[test]
    fn load_key_from_key_file_hex_and_raw() {
        let dir = tmp_dir("keyfile");
        // Hex file (recommended operator format).
        let hex_path = write_hex_key(&dir, "key.hex", 0xAB);
        let loaded = load_caldav_key_from(Some(hex_path.to_str().unwrap()), None)
            .unwrap()
            .expect("key loads from hex file");
        assert_eq!(*loaded.expose(), [0xAB; 32]);
        // Raw 32-byte file.
        let raw_path = dir.join("key.raw");
        std::fs::write(&raw_path, [0xCD; 32]).unwrap();
        let loaded = load_caldav_key_from(Some(raw_path.to_str().unwrap()), None)
            .unwrap()
            .expect("key loads from raw file");
        assert_eq!(*loaded.expose(), [0xCD; 32]);
        // A blank key-file value is ignored (same trim rule as the env read).
        assert!(load_caldav_key_from(Some("   "), None).unwrap().is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_key_from_credentials_directory() {
        let dir = tmp_dir("creds");
        std::fs::write(dir.join(CREDENTIAL_NAME), "ab".repeat(32)).unwrap();
        let loaded = load_caldav_key_from(None, Some(dir.to_str().unwrap()))
            .unwrap()
            .expect("key loads from the systemd credential");
        assert_eq!(*loaded.expose(), [0xAB; 32]);
        // A blank key-file value does not mask the credentials directory.
        let loaded = load_caldav_key_from(Some(" "), Some(dir.to_str().unwrap()))
            .unwrap()
            .expect("blank key file falls through to the credential");
        assert_eq!(*loaded.expose(), [0xAB; 32]);
        // Directory set but the credential file is absent → not provisioned.
        let empty = tmp_dir("creds-empty");
        assert!(
            load_caldav_key_from(None, Some(empty.to_str().unwrap()))
                .unwrap()
                .is_none()
        );
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&empty).ok();
    }

    #[test]
    fn load_key_absent_is_none_and_invalid_is_loud() {
        // Nothing provisioned → Ok(None) (the boot-level fail-closed check
        // decides whether that is fatal).
        assert!(load_caldav_key_from(None, None).unwrap().is_none());
        // A present-but-malformed key file is a LOUD error, never None.
        let dir = tmp_dir("badkey");
        let bad = dir.join("key");
        std::fs::write(&bad, b"not-a-key").unwrap();
        let err = load_caldav_key_from(Some(bad.to_str().unwrap()), None)
            .expect_err("malformed key file must error");
        assert!(matches!(err, KeyLoadError::InvalidFormat { .. }));
        let msg = err.to_string();
        assert!(!msg.contains("not-a-key"), "error leaked file content");
        // Unreadable file is also loud.
        let missing = dir.join("missing");
        assert!(matches!(
            load_caldav_key_from(Some(missing.to_str().unwrap()), None)
                .expect_err("missing key file must error"),
            KeyLoadError::Io { .. }
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn key_file_wins_over_credentials_directory() {
        let dir = tmp_dir("priority");
        let cred_dir = dir.join("creds");
        std::fs::create_dir_all(&cred_dir).unwrap();
        std::fs::write(cred_dir.join(CREDENTIAL_NAME), "ab".repeat(32)).unwrap();
        let file_path = write_hex_key(&dir, "key", 0xCD);
        let loaded = load_caldav_key_from(
            Some(file_path.to_str().unwrap()),
            Some(cred_dir.to_str().unwrap()),
        )
        .unwrap()
        .expect("key loads");
        assert_eq!(*loaded.expose(), [0xCD; 32], "explicit key file must win");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn provisioned_key_maps_every_non_key_outcome_to_no_key_provisioned() {
        assert_eq!(
            provisioned_key(Ok(None)).unwrap_err(),
            CryptoError::NoKeyProvisioned
        );
        let invalid = KeyLoadError::InvalidFormat {
            path: "/fixture/key".to_string(),
        };
        assert_eq!(
            provisioned_key(Err(invalid)).unwrap_err(),
            CryptoError::NoKeyProvisioned
        );
        let io = KeyLoadError::Io {
            path: "/fixture/missing".to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "fixture"),
        };
        assert_eq!(
            provisioned_key(Err(io)).unwrap_err(),
            CryptoError::NoKeyProvisioned
        );
        let key = test_key();
        assert_eq!(
            *provisioned_key(Ok(Some(key.clone()))).unwrap().expose(),
            *key.expose()
        );
    }

    #[test]
    fn encrypt_stored_roundtrips_and_hides_plaintext() {
        let dir = tmp_dir("encrypt-stored");
        let key_path = write_hex_key(&dir, "key.hex", 0xAB);
        let load = || load_caldav_key_from(Some(key_path.to_str().unwrap()), None);
        let blob = encrypt_stored_from(load(), b"fixture-secret").expect("key provisioned");
        assert!(is_encrypted_blob(&blob));
        assert!(
            !blob
                .windows(b"fixture-secret".len())
                .any(|w| w == b"fixture-secret"),
            "plaintext must not appear in the stored blob"
        );
        // Round-trip through the decrypt path with the same key provisioned.
        let decrypted = decrypt_stored_from(load(), &blob).expect("same key decrypts");
        assert_eq!(decrypted, b"fixture-secret");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stored_path_fails_closed_without_key() {
        // No key provisioned ⇒ fail closed, never returns plaintext for
        // storage…
        assert_eq!(
            encrypt_stored_from(Ok(None), b"fixture-secret"),
            Err(CryptoError::NoKeyProvisioned),
            "no key ⇒ fail closed, never returns plaintext for storage"
        );
        // …and even a well-formed blob cannot be decrypted without the key.
        let key = test_key();
        let blob = encrypt(&key, b"fixture-secret");
        assert_eq!(
            decrypt_stored_from(Ok(None), &blob),
            Err(CryptoError::NoKeyProvisioned),
            "no key ⇒ fail closed, never returns plaintext"
        );
    }

    #[test]
    fn encrypt_stored_fails_closed_with_unloadable_key_file() {
        let dir = tmp_dir("encrypt-badkey");
        // Malformed key file ⇒ fail closed.
        let bad = dir.join("key");
        std::fs::write(&bad, b"not-a-key").unwrap();
        let loaded = load_caldav_key_from(Some(bad.to_str().unwrap()), None);
        assert!(matches!(loaded, Err(KeyLoadError::InvalidFormat { .. })));
        assert_eq!(
            encrypt_stored_from(loaded, b"fixture-secret"),
            Err(CryptoError::NoKeyProvisioned),
            "malformed key file ⇒ fail closed"
        );
        // Unreadable key file ⇒ fail closed too.
        let missing = dir.join("missing");
        let loaded = load_caldav_key_from(Some(missing.to_str().unwrap()), None);
        assert!(matches!(loaded, Err(KeyLoadError::Io { .. })));
        assert_eq!(
            encrypt_stored_from(loaded, b"fixture-secret"),
            Err(CryptoError::NoKeyProvisioned),
            "unreadable key file ⇒ fail closed"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn decrypt_stored_refuses_legacy_plaintext() {
        let dir = tmp_dir("decrypt-legacy");
        let key_path = write_hex_key(&dir, "key.hex", 0xAB);
        let loaded = load_caldav_key_from(Some(key_path.to_str().unwrap()), None);
        // A legacy plaintext row (no magic prefix) is refused, not returned.
        let legacy = b"legacy-plaintext-password".to_vec();
        assert_eq!(
            decrypt_stored_from(loaded, &legacy),
            Err(CryptoError::LegacyPlaintext)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn decrypt_stored_refuses_tampered_blob() {
        let dir = tmp_dir("decrypt-tampered");
        let key_path = write_hex_key(&dir, "key.hex", 0xAB);
        let loaded = load_caldav_key_from(Some(key_path.to_str().unwrap()), None);
        let key = CaldavKey::from_bytes([0xAB; 32]);
        let mut blob = encrypt(&key, b"fixture-secret");
        let last = blob.len() - 1;
        blob[last] ^= 0x01;
        assert_eq!(
            decrypt_stored_from(loaded, &blob),
            Err(CryptoError::AuthenticationFailed)
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
