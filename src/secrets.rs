//! Secret newtypes: values that must never ride `Debug` into logs (TM-P1-05).

use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// A string secret whose `Debug`/`Display` rendering is always `***`.
///
/// Used for `admin.password_hash` and the inert `[smtp]`/`[[caldav]]`
/// credential fields so a `{:?}` of the runtime config can never leak them
/// (SaussuNet `SecretString` precedent).
#[derive(Clone, PartialEq, Eq, Serialize, Default)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// Deliberate, named access — the only way to read the plaintext.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(***)")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl<'de> Deserialize<'de> for SecretString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(String::deserialize(deserializer)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_and_display_redact() {
        let s = SecretString::new("hunter2-super-secret".into());
        assert!(!format!("{s:?}").contains("hunter2"));
        assert!(!format!("{s}").contains("hunter2"));
        assert!(format!("{s:?}").contains("***"));
        assert_eq!(s.expose(), "hunter2-super-secret");
    }

    #[test]
    fn deserializes_from_string() {
        let s: SecretString = serde_json::from_str("\"tok\"").unwrap();
        assert_eq!(s.expose(), "tok");
    }
}
