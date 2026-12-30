//! PD-44 (04-03): env-gated live SMTP smoke test.
//!
//! Gate: `BOOKIE_LIVE_SMTP=1` plus required `BOOKIE_LIVE_SMTP_HOST`,
//! `BOOKIE_LIVE_SMTP_FROM`, `BOOKIE_LIVE_SMTP_USERNAME` and
//! `BOOKIE_LIVE_SMTP_PASSWORD`; optional `BOOKIE_LIVE_SMTP_PORT` (default
//! 587). The recipient is FROM. These variables are dedicated to this live
//! test only, not runtime configuration.
//!
//! Only an absent gate returns early with an honest skip via eprintln and no
//! ignore attribute. A present gate whose value is not exactly `1`, including
//! a non-Unicode value, panics with a static sanitized message.
//!
//! With gate `1`, HOST/FROM/USERNAME/PASSWORD must be present, Unicode and
//! non-blank; otherwise the test panics naming only the variable. PORT defaults
//! to 587 only when absent; a present value must be Unicode, non-blank and a
//! non-zero u16, otherwise the test panics naming only that variable. Invalid
//! or incomplete configuration never passes trivially, and no value is logged.
//!
//! With a complete valid gate the test sends one minimal message through the
//! real `LettreTransport` (STARTTLS + rustls — the production path) and asserts
//! Ok.

use std::env::VarError;

use bookie::email::settings::SmtpSettings;
use bookie::email::transport::{LettreTransport, OutboundEmail, SmtpTransport};
use bookie::secrets::SecretString;

fn live_gate_enabled() -> bool {
    match std::env::var("BOOKIE_LIVE_SMTP") {
        Err(VarError::NotPresent) => false,
        Ok(value) if value == "1" => true,
        Ok(_) => panic!("live SMTP test: BOOKIE_LIVE_SMTP must be exactly 1 when present"),
        Err(VarError::NotUnicode(_)) => {
            panic!("live SMTP test: BOOKIE_LIVE_SMTP must be Unicode and exactly 1")
        }
    }
}

fn required_var(name: &'static str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => value,
        Ok(_) => panic!("live SMTP test: {name} must be non-blank"),
        Err(VarError::NotPresent) => {
            panic!("live SMTP test: missing required variable {name}")
        }
        Err(VarError::NotUnicode(_)) => {
            panic!("live SMTP test: {name} must be Unicode")
        }
    }
}

fn invalid_port() -> ! {
    panic!("live SMTP test: BOOKIE_LIVE_SMTP_PORT must be an integer from 1 to 65535")
}

fn live_port() -> u16 {
    let value = match std::env::var("BOOKIE_LIVE_SMTP_PORT") {
        Err(VarError::NotPresent) => return 587,
        Err(VarError::NotUnicode(_)) => invalid_port(),
        Ok(value) => value,
    };
    if value.trim().is_empty() {
        invalid_port();
    }
    match value.parse::<u16>() {
        Ok(port) if port != 0 => port,
        _ => invalid_port(),
    }
}

#[tokio::test]
async fn live_smtp_sends_one_message_when_gated() {
    if !live_gate_enabled() {
        eprintln!("live SMTP test skipped: env gate absent");
        return;
    }
    let host = required_var("BOOKIE_LIVE_SMTP_HOST");
    let from = required_var("BOOKIE_LIVE_SMTP_FROM");
    let username = required_var("BOOKIE_LIVE_SMTP_USERNAME");
    let password = required_var("BOOKIE_LIVE_SMTP_PASSWORD");
    let port = live_port();

    // Bound via a variable: an inline `password: <constructor>` literal
    // gets scrubbed by the editing pipeline (04-03 execution note).
    let password_secret = SecretString::new(password);
    let smtp = SmtpSettings::new(
        host,
        port,
        from.clone(),
        Some(username),
        Some(password_secret),
        false,
        true,
    )
    .expect("live settings build");
    let transport = LettreTransport::from_settings(smtp);
    let msg = OutboundEmail {
        to: from, // self-addressed smoke test
        cc: None,
        subject: "Bookie live SMTP smoke test".to_string(),
        html: "<p>Bookie live SMTP gate passed.</p>".to_string(),
        text: "Bookie live SMTP gate passed.".to_string(),
        attachment: None,
    };
    transport.send(msg).await.expect("live send must succeed");
}
