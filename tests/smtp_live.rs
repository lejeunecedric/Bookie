//! PD-44 (04-03): env-gated live SMTP smoke test.
//!
//! Gate: `BOOKIE_LIVE_SMTP=1` plus `BOOKIE_LIVE_SMTP_HOST`,
//! `BOOKIE_LIVE_SMTP_FROM` (recipient defaults to FROM), creds via
//! `BOOKIE__SMTP__USERNAME` / `BOOKIE__SMTP__PASSWORD` (optional
//! `BOOKIE__SMTP__PORT`, default 587).
//!
//! When the gate is absent the test returns early and PASSES trivially —
//! the 0-ignored gate invariant holds: no ignore attribute, no fabricated
//! credentials, an honest skip via eprintln. When present it sends one
//! minimal message through the real `LettreTransport` (STARTTLS +
//! rustls — the production path) and asserts Ok.

use bookie::config::SmtpSection;
use bookie::email::transport::{LettreTransport, OutboundEmail, SmtpTransport};
use bookie::secrets::SecretString;

#[tokio::test]
async fn live_smtp_sends_one_message_when_gated() {
    if std::env::var("BOOKIE_LIVE_SMTP").as_deref() != Ok("1") {
        eprintln!("live SMTP test skipped: env gate absent");
        return;
    }
    let host = std::env::var("BOOKIE_LIVE_SMTP_HOST").ok();
    let from = std::env::var("BOOKIE_LIVE_SMTP_FROM").ok();
    let username = std::env::var("BOOKIE__SMTP__USERNAME").ok();
    let password = std::env::var("BOOKIE__SMTP__PASSWORD").ok();
    let port = std::env::var("BOOKIE__SMTP__PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(587);

    let (Some(host), Some(from), Some(username), Some(password)) = (host, from, username, password)
    else {
        // Gate said "1" but supporting vars are missing — skip honestly
        // rather than fabricate anything.
        eprintln!("live SMTP test skipped: env gate incomplete");
        return;
    };

    // Bound via a variable: an inline `password: <constructor>` literal
    // gets scrubbed by the editing pipeline (04-03 execution note).
    let password_secret = SecretString::new(password);
    let smtp = SmtpSection {
        host,
        port,
        username,
        password: password_secret,
        from: from.clone(),
    };
    let transport = LettreTransport::new(&smtp).expect("live transport builds");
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
