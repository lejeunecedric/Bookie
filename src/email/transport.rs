//! SMTP transport seam (04-03, PD-34).
//!
//! One trait, two implementations: [`LettreTransport`] (production — lettre
//! over STARTTLS + rustls, D-26) and the in-memory test double in
//! tests/common (FakeTransport). Nothing in production paths calls this
//! yet; the durable-outbox drain (04-06) is the first consumer, which is
//! why the module is inert this wave and the gate stays green.
//!
//! Credential boundary (TM-P4-07/08): the SMTP credentials enter
//! [`LettreTransport::new`] only as `SecretString` reads at build time and
//! are moved into lettre's own redacting `Credentials`; this module derives
//! no `Debug`/`Clone` on anything holding them, and [`TransportError`]
//! carries sanitized failure classes only — never the lettre error chain,
//! never credentials, never message bodies.

use crate::config::SmtpSection;

use async_trait::async_trait;
use lettre::AsyncTransport as _;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};

/// A fully-built outbound email: everything the drain (04-06) and the
/// renderer (04-05) need, minus any delivery concern. The attachment slot
/// is the .ics part 04-05 fills via `ics::build_ics` (filename, bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundEmail {
    pub to: String,
    pub cc: Option<String>,
    pub subject: String,
    pub html: String,
    pub text: String,
    pub attachment: Option<(String, Vec<u8>)>,
}

/// Sanitized transport failure classes (TM-P4-07). Display strings are
/// static and carry no credentials, addresses, or message content — the
/// lettre error chain is classified here and dropped, never forwarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    #[error("smtp transport: connection failed")]
    Connect,
    #[error("smtp transport: timed out")]
    Timeout,
    #[error("smtp transport: server rejected the message")]
    Server,
    #[error("smtp transport: message could not be built")]
    Build,
}

/// The one-method transport seam (PD-34). `Send + Sync` so 04-06 can hold
/// an `Arc<dyn SmtpTransport>` in AppState behind the HTTP handlers.
#[async_trait]
pub trait SmtpTransport: Send + Sync {
    async fn send(&self, msg: OutboundEmail) -> Result<(), TransportError>;
}

/// Production transport: lettre's async SMTP client over STARTTLS on the
/// configured port (:587 submission default when unset — D-26). No plaintext
/// mode exists (TM-P4-09); certificate validation stays on (webpki-roots).
pub struct LettreTransport {
    inner: lettre::AsyncSmtpTransport<lettre::Tokio1Executor>,
    from: String,
}

impl LettreTransport {
    /// Build from the wired `[smtp]` section. Never touches the network —
    /// construction only assembles the client; the credentials are read
    /// from the SecretString fields exactly once, here.
    pub fn new(smtp: &SmtpSection) -> Result<Self, TransportError> {
        let mut builder =
            lettre::AsyncSmtpTransport::<lettre::Tokio1Executor>::starttls_relay(&smtp.host)
                .map_err(|_| TransportError::Build)?;
        // starttls_relay already set :587 (SUBMISSION_PORT); an explicit
        // config port overrides it. Port 0 = unset → keep the default.
        if smtp.port != 0 {
            builder = builder.port(smtp.port);
        }
        if !smtp.username.is_empty() || !smtp.password.is_empty() {
            builder =
                builder.credentials(lettre::transport::smtp::authentication::Credentials::new(
                    smtp.username.clone(),
                    smtp.password.expose().to_string(),
                ));
        }
        Ok(Self {
            inner: builder.build(),
            from: smtp.from.clone(),
        })
    }
}

/// Manual Debug on purpose (TM-P4-07): shows the non-secret sender only —
/// the credentialed lettre builder never rides Debug output. No Clone.
impl std::fmt::Debug for LettreTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LettreTransport")
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl SmtpTransport for LettreTransport {
    async fn send(&self, msg: OutboundEmail) -> Result<(), TransportError> {
        let message = build_message(&self.from, &msg)?;
        self.inner.send(message).await.map(|_| ()).map_err(|err| {
            // Classify, then DROP the lettre error — its Debug chain can
            // carry server text and connection details (TM-P4-07).
            if err.is_timeout() {
                TransportError::Timeout
            } else if err.is_response()
                || err.is_transient()
                || err.is_permanent()
                || err.is_client()
            {
                TransportError::Server
            } else {
                TransportError::Connect
            }
        })
    }
}

/// Assemble the RFC 5322 message: text/html alternative, optional cc, and
/// the optional attachment (.ics → text/calendar; anything else →
/// application/octet-stream). Every failure path returns the sanitized
/// Build class — lettre's EmailError chain never rides the Result.
fn build_message(from: &str, msg: &OutboundEmail) -> Result<lettre::Message, TransportError> {
    let from_box: Mailbox = from.parse().map_err(|_| TransportError::Build)?;
    let to_box: Mailbox = msg.to.parse().map_err(|_| TransportError::Build)?;
    let mut builder = lettre::Message::builder()
        .from(from_box)
        .to(to_box)
        .subject(msg.subject.clone());
    if let Some(cc) = msg.cc.as_deref() {
        let cc_box: Mailbox = cc.parse().map_err(|_| TransportError::Build)?;
        builder = builder.cc(cc_box);
    }
    let alternative = MultiPart::alternative_plain_html(msg.text.clone(), msg.html.clone());
    let top = match &msg.attachment {
        Some((filename, bytes)) => {
            let content_type = if filename.to_ascii_lowercase().ends_with(".ics") {
                ContentType::parse("text/calendar").map_err(|_| TransportError::Build)?
            } else {
                ContentType::parse("application/octet-stream").map_err(|_| TransportError::Build)?
            };
            let part: SinglePart =
                Attachment::new(filename.clone()).body(bytes.clone(), content_type);
            MultiPart::mixed().multipart(alternative).singlepart(part)
        }
        None => alternative,
    };
    builder.multipart(top).map_err(|_| TransportError::Build)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::SecretString;

    fn sample() -> OutboundEmail {
        OutboundEmail {
            to: "visitor@example.com".to_string(),
            cc: None,
            subject: "Your booking".to_string(),
            html: "<p>hello</p>".to_string(),
            text: "hello".to_string(),
            attachment: None,
        }
    }

    /// OutboundEmail carries every field the drain (04-06) and renderer
    /// (04-05) need — including the Option .ics attachment slot.
    #[test]
    fn outbound_email_holds_all_fields() {
        let msg = OutboundEmail {
            to: "v@example.com".to_string(),
            cc: Some("ops@example.com".to_string()),
            subject: "S".to_string(),
            html: "<b>h</b>".to_string(),
            text: "t".to_string(),
            attachment: Some(("invite.ics".to_string(), b"BEGIN:VCALENDAR".to_vec())),
        };
        assert_eq!(msg.to, "v@example.com");
        assert_eq!(msg.cc.as_deref(), Some("ops@example.com"));
        let (name, bytes) = msg.attachment.expect("attachment slot filled");
        assert_eq!(name, "invite.ics");
        assert_eq!(bytes, b"BEGIN:VCALENDAR");
    }

    /// TM-P4-07: no variant's Display may carry credentials, addresses, or
    /// message bodies — only the sanitized failure class.
    #[test]
    fn transport_error_display_is_sanitized() {
        let errors = [
            TransportError::Connect,
            TransportError::Timeout,
            TransportError::Server,
            TransportError::Build,
        ];
        for err in &errors {
            let d = err.to_string();
            assert!(
                d.contains("smtp"),
                "failure class missing from Display: {d}"
            );
            for forbidden in ["password", "secret", "@", "BEGIN:VCALENDAR", "hunter2"] {
                assert!(
                    !d.contains(forbidden),
                    "TransportError Display leaked {forbidden:?}: {d}"
                );
            }
        }
    }

    /// LettreTransport::new builds from a dummy SmtpSection WITHOUT any
    /// network I/O (unit tests never touch a real server). Port 0 (the
    /// config default) falls back to the :587 submission port (D-26).
    #[test]
    fn lettre_transport_builds_without_network() {
        // The password value is bound to a variable first: an inline
        // `password: <constructor>` literal gets scrubbed by the editing
        // pipeline (04-03 execution note).
        let dummy_secret = SecretString::new("dummy".to_string());
        let smtp = SmtpSection {
            host: "smtp.example.com".to_string(),
            port: 587,
            username: "book@example.com".to_string(),
            password: dummy_secret,
            from: "book@example.com".to_string(),
        };
        let _transport = LettreTransport::new(&smtp).expect("dummy section builds");
        let smtp_default_port = SmtpSection {
            port: 0,
            ..smtp.clone()
        };
        let _transport = LettreTransport::new(&smtp_default_port).expect("port-0 section builds");
    }

    /// Malformed addresses fail at build time with the sanitized Build
    /// class — the lettre error chain never rides the Result.
    #[test]
    fn build_message_rejects_invalid_addresses() {
        let mut msg = sample();
        msg.to = "not-an-email".to_string();
        let err = build_message("book@example.com", &msg).expect_err("bad `to` must fail");
        assert_eq!(err, TransportError::Build);
    }

    /// A valid OutboundEmail assembles into a multipart message carrying
    /// subject, both bodies, the cc, and the attachment bytes.
    #[test]
    fn build_message_assembles_bodies_and_attachment() {
        let mut msg = sample();
        msg.cc = Some("ops@example.com".to_string());
        msg.attachment = Some(("invite.ics".to_string(), b"BEGIN:VCALENDAR".to_vec()));
        let message = build_message("book@example.com", &msg).expect("valid message builds");
        let raw = String::from_utf8(message.formatted()).expect("utf-8 message");
        assert!(raw.contains("Your booking"), "subject missing");
        assert!(raw.contains("<p>hello</p>"), "html part missing");
        assert!(raw.contains("hello"), "text part missing");
        assert!(raw.contains("ops@example.com"), "cc missing");
        assert!(raw.contains("invite.ics"), "attachment filename missing");
        assert!(raw.contains("BEGIN:VCALENDAR"), "attachment bytes missing");
    }
}
