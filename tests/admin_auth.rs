//! 06-01 acceptance tests: admin authentication (AUTH-01/AUTH-02, D-51…D-54).
//!
//! Behavior-first TDD (D-63): every case here was observed RED before its
//! implementation existed and GREEN after (evidence in 06-01-SUMMARY.md).
//! Router-level flows drive the PRODUCTION router via
//! `tower::ServiceExt::oneshot` with real SQLite state inspection (D-65).

mod common;

use argon2::{Argon2, PasswordHasher};
use chrono::Duration;
use common::*;

use bookie::config::{RuntimeConfig, resolve};
use bookie::db::models::sha256_hex;
use bookie::db::{SessionStore, Store};
use bookie::http::admin::auth::verify_admin_password;
use bookie::secrets::SecretString;

pub const ADMIN_PASSWORD: &str = "correct horse battery staple";

/// Test config whose `[admin].password_hash` is a real argon2id PHC of
/// `password` (D-51: the config hash is the only credential; the salt is
/// OS-random per hash, exactly like `bookie hash-password`).
pub fn admin_cfg(password: &str) -> RuntimeConfig {
    let mut fc = test_file_config();
    let phc = Argon2::default()
        .hash_password(password.as_bytes())
        .expect("argon2id hash")
        .to_string();
    fc.admin.password_hash = SecretString::new(phc);
    resolve(fc).expect("admin test config resolves")
}

// ---------------------------------------------------------------------------
// Task 1 — credential verification + session persistence
// ---------------------------------------------------------------------------

#[test]
fn argon2_verify_accepts_correct_password_and_rejects_wrong() {
    let cfg = admin_cfg(ADMIN_PASSWORD);
    let phc = cfg.admin.password_hash.expose();
    assert!(
        verify_admin_password(phc, ADMIN_PASSWORD),
        "correct password must verify against the config PHC"
    );
    assert!(
        !verify_admin_password(phc, "wrong password"),
        "wrong password must not verify"
    );
    // Fail-closed on malformed / unset config values: no panic, no oracle.
    assert!(!verify_admin_password("not-a-phc", ADMIN_PASSWORD));
    assert!(!verify_admin_password("", ADMIN_PASSWORD));
}

#[tokio::test]
async fn session_store_roundtrip_stores_hash_only() {
    let store = Store::connect_memory().await.expect("memory store");
    let sessions = SessionStore::new(store.pool().clone());
    let now = fixed_now();

    let issued = sessions.create(now).await.expect("create session");
    assert_eq!(issued.token.len(), 64, "32 random bytes rendered as hex");
    assert_eq!(issued.csrf_token.len(), 64, "per-session CSRF secret");

    // Lookup by SHA-256 hash works; the plaintext never touches the DB.
    let row = sessions
        .validate(&issued.token, now)
        .await
        .expect("validate")
        .expect("fresh session validates");
    assert_eq!(row.token_hash, sha256_hex(&issued.token));
    assert_eq!(row.csrf_hash, sha256_hex(&issued.csrf_token));
    assert_ne!(row.token_hash, issued.token, "plaintext token in DB");
    assert_ne!(row.csrf_hash, issued.csrf_token, "plaintext CSRF in DB");

    // Raw SQL inspection (D-65): only hashes are persisted.
    let (stored_hash, stored_csrf): (String, String) =
        sqlx::query_as("SELECT token_hash, csrf_hash FROM sessions")
            .fetch_one(store.pool())
            .await
            .expect("session row");
    assert_eq!(stored_hash, sha256_hex(&issued.token));
    assert_eq!(stored_csrf, sha256_hex(&issued.csrf_token));

    // Unknown token → None (fail closed).
    assert!(
        sessions
            .validate(&"0".repeat(64), now)
            .await
            .expect("validate")
            .is_none(),
        "unknown token must not validate"
    );
}

#[tokio::test]
async fn expired_session_is_rejected() {
    let store = Store::connect_memory().await.expect("memory store");
    let sessions = SessionStore::new(store.pool().clone());
    let now = fixed_now();
    let issued = sessions.create(now).await.expect("create session");

    // 8 h TTL (D-52): inside the window validates…
    assert!(
        sessions
            .validate(&issued.token, now + Duration::hours(7))
            .await
            .expect("validate")
            .is_some(),
        "session inside the 8h window must validate"
    );
    // …at and past expiry it is rejected.
    assert!(
        sessions
            .validate(&issued.token, now + Duration::hours(8))
            .await
            .expect("validate")
            .is_none(),
        "session at expiry must be rejected"
    );
    assert!(
        sessions
            .validate(&issued.token, now + Duration::hours(9))
            .await
            .expect("validate")
            .is_none(),
        "session past expiry must be rejected"
    );
}

#[tokio::test]
async fn destroy_invalidates_server_side() {
    let store = Store::connect_memory().await.expect("memory store");
    let sessions = SessionStore::new(store.pool().clone());
    let now = fixed_now();
    let issued = sessions.create(now).await.expect("create session");

    assert!(
        sessions.destroy(&issued.token).await.expect("destroy"),
        "destroying a live session reports true"
    );
    assert!(
        sessions
            .validate(&issued.token, now)
            .await
            .expect("validate")
            .is_none(),
        "destroyed session must not validate (D-52 server-side invalidation)"
    );
    assert!(
        !sessions
            .destroy(&issued.token)
            .await
            .expect("destroy again"),
        "destroying a missing session reports false"
    );
}
