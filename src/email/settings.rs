//! Validated SMTP settings shared by the dashboard, transport and CalDAV.
//!
//! The sender is stored only as the canonical addr-spec from `Mailbox.email`.
//! Display-name and angle-addr forms are rejected so the same value is safe
//! for SMTP envelopes/headers and `ORGANIZER:mailto:` in iCalendar.

use lettre::message::Mailbox;
use thiserror::Error;

use crate::secrets::SecretString;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SettingsError {
    #[error("smtp host must not be empty")]
    EmptyHost,
    #[error("smtp port must be between 1 and 65535")]
    InvalidPort,
    #[error("smtp sender must be a valid addr-spec")]
    InvalidSender,
    #[error("smtp sender must not contain a display name")]
    DisplayNameSender,
    #[error("smtp sender must be a canonical addr-spec without angle brackets or comments")]
    NonCanonicalSender,
    #[error("smtp username and password must be supplied together")]
    IncompleteAuth,
    #[error("smtp username must not be empty when authentication is used")]
    EmptyUsername,
    #[error("smtp password must not be empty when authentication is used")]
    EmptyPassword,
    #[error("stored smtp settings are invalid")]
    InvalidStoredSettings,
}

/// Parse and canonicalize the one FROM value shared by SMTP and CalDAV.
/// Surrounding form whitespace is tolerated; the persisted value is not.
pub fn canonical_sender(value: &str) -> Result<String, SettingsError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(SettingsError::InvalidSender);
    }
    let mailbox: Mailbox = trimmed.parse().map_err(|_| SettingsError::InvalidSender)?;
    if mailbox.name.is_some() {
        return Err(SettingsError::DisplayNameSender);
    }
    let email = mailbox.email.to_string();
    if email != trimmed {
        return Err(SettingsError::NonCanonicalSender);
    }
    Ok(email)
}

/// A validated settings snapshot. `password` is plaintext only in memory;
/// the DB store encrypts it before any SQL write. Debug is derived deliberately:
/// `SecretString` redacts the only secret field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpSettings {
    host: String,
    port: u16,
    sender: String,
    username: Option<String>,
    password: Option<SecretString>,
    allow_private: bool,
    delivery_verified: bool,
}

impl SmtpSettings {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        host: String,
        port: u16,
        sender: String,
        username: Option<String>,
        password: Option<SecretString>,
        allow_private: bool,
        delivery_verified: bool,
    ) -> Result<Self, SettingsError> {
        let host = host.trim().to_string();
        if host.is_empty() {
            return Err(SettingsError::EmptyHost);
        }
        if port == 0 {
            return Err(SettingsError::InvalidPort);
        }
        let sender = canonical_sender(&sender)?;
        match (&username, &password) {
            (None, None) => {}
            (Some(username), Some(password)) => {
                if username.trim().is_empty() {
                    return Err(SettingsError::EmptyUsername);
                }
                if password.is_empty() {
                    return Err(SettingsError::EmptyPassword);
                }
            }
            _ => return Err(SettingsError::IncompleteAuth),
        }
        Ok(Self {
            host,
            port,
            sender,
            username,
            password,
            allow_private,
            delivery_verified,
        })
    }

    /// D13 snapshot used by clear-auth: connection fields remain visible,
    /// credentials are gone and delivery must be verified again.
    #[must_use]
    pub fn without_auth(&self) -> Self {
        Self {
            username: None,
            password: None,
            delivery_verified: false,
            ..self.clone()
        }
    }

    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    #[must_use]
    pub fn sender(&self) -> &str {
        &self.sender
    }

    #[must_use]
    pub fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    #[must_use]
    pub fn password(&self) -> Option<&SecretString> {
        self.password.as_ref()
    }

    #[must_use]
    pub fn allow_private(&self) -> bool {
        self.allow_private
    }

    #[must_use]
    pub fn delivery_verified(&self) -> bool {
        self.delivery_verified
    }
}

/// Admin projection. There is intentionally no password or ciphertext field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpAdminView {
    pub host: String,
    pub port: u16,
    pub sender: String,
    pub username: Option<String>,
    pub has_password: bool,
    pub allow_private: bool,
    pub delivery_verified: bool,
    pub updated_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_is_canonical_addr_spec_only() {
        assert_eq!(
            canonical_sender("  book@example.com  ").unwrap(),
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
    }

    #[test]
    fn settings_debug_redacts_password() {
        let settings = SmtpSettings::new(
            "smtp.example.com".into(),
            587,
            "book@example.com".into(),
            Some("book@example.com".into()),
            Some(SecretString::new("synthetic-settings-secret".into())),
            false,
            false,
        )
        .unwrap();
        let debug = format!("{settings:?}");
        assert!(debug.contains("***"));
        assert!(!debug.contains("synthetic-settings-secret"));
    }
}
