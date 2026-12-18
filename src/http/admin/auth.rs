//! Verification of the single configured host credential.

use argon2::{Argon2, PasswordHash, PasswordVerifier};

/// Verify a plaintext password against the configured Argon2 PHC. Malformed
/// or unset hashes fail closed without exposing whether an account exists.
#[must_use]
pub fn verify_admin_password(encoded: &str, password: &str) -> bool {
    let Ok(hash) = PasswordHash::new(encoded) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .is_ok()
}
