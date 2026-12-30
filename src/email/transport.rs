//! SMTP transport seam and pinned lettre implementation (Phase 8 / D5-D11).
//!
//! Production resolves through a blocking resolver inside `spawn_blocking`,
//! validates EVERY answer with the SMTP-specific SSRF policy, then builds
//! lettre with the normalized IP, explicit port/timeout and mandatory STARTTLS.
//! TLS SNI/certificate verification still uses the original host. One outer
//! deadline covers DNS + connect + STARTTLS + auth + DATA + final response.
//!
//! The high-level lettre builder does not expose MAIL/RCPT/DATA callbacks.
//! Following the approved 08-03 arbitration, failures whose phase/outcome is
//! not certain are conservatively `Unknown` + `outcome_unknown=true`; Bookie
//! never infers a command from an SMTP code and never retries cross-IP.

use std::net::{IpAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lettre::AsyncTransport as _;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};

use crate::email::settings::SmtpSettings;
use crate::email::ssrf::validate_resolved;

pub const DEFAULT_SMTP_DEADLINE: Duration = Duration::from_secs(30);

/// A fully-built outbound email: everything the drain and renderer need,
/// minus any delivery concern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundEmail {
    pub to: String,
    pub cc: Option<String>,
    pub subject: String,
    pub html: String,
    pub text: String,
    pub attachment: Option<(String, Vec<u8>)>,
}

/// Sanitized public failure classes. Display strings are static and carry no
/// credentials, addresses, server responses or message content.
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
    #[error("smtp transport: not configured")]
    NotConfigured,
}

/// Internal failure phase. `Unknown` is deliberate when high-level lettre
/// cannot prove the command phase; it must never be replaced by a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailurePhase {
    Build,
    Dns,
    Policy,
    StartTls,
    Unknown,
}

/// Detailed but sanitized failure retained for manager/admin decisions.
/// Only an enum phase, a boolean and a numeric SMTP code are stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{class}")]
pub struct TransportFailure {
    class: TransportError,
    phase: FailurePhase,
    outcome_unknown: bool,
    smtp_code: Option<u16>,
}

impl TransportFailure {
    /// Construct a detailed failure exclusively from sanitized public types.
    /// Test transports can inject a phase/outcome without inventing raw errors.
    #[must_use]
    pub fn from_parts(
        class: TransportError,
        phase: FailurePhase,
        outcome_unknown: bool,
        smtp_code: Option<u16>,
    ) -> Self {
        Self {
            class,
            phase,
            outcome_unknown,
            smtp_code,
        }
    }

    #[must_use]
    pub fn class(&self) -> TransportError {
        self.class
    }

    #[must_use]
    pub fn phase(&self) -> FailurePhase {
        self.phase
    }

    #[must_use]
    pub fn outcome_unknown(&self) -> bool {
        self.outcome_unknown
    }

    #[must_use]
    pub fn smtp_code(&self) -> Option<u16> {
        self.smtp_code
    }

    /// Only failures proven to happen before message submission invalidate a
    /// cached pin. Unknown/post-send-start outcomes retain the same IP.
    #[must_use]
    pub fn invalidates_pin(&self) -> bool {
        matches!(
            self.phase,
            FailurePhase::Build | FailurePhase::Dns | FailurePhase::Policy | FailurePhase::StartTls
        )
    }
}

impl From<TransportError> for TransportFailure {
    fn from(class: TransportError) -> Self {
        let phase = if class == TransportError::Build {
            FailurePhase::Build
        } else {
            FailurePhase::Unknown
        };
        let outcome_unknown = matches!(
            class,
            TransportError::Connect | TransportError::Timeout | TransportError::Server
        );
        Self::from_parts(class, phase, outcome_unknown, None)
    }
}

/// Blocking DNS seam. Production uses `ToSocketAddrs`; tests can inject mixed
/// answers or a delayed resolver without changing production network policy.
pub trait SmtpResolver: Send + Sync {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>>;
}

#[derive(Debug, Default)]
pub struct SystemResolver;

impl SmtpResolver for SystemResolver {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<IpAddr>> {
        Ok((host, port)
            .to_socket_addrs()?
            .map(|address| address.ip())
            .collect())
    }
}

/// Transport seam used by the durable outbox. Existing implementations only
/// need `send`; admin candidate tests opt into detailed sanitized failures by
/// overriding `send_detailed`.
#[async_trait]
pub trait SmtpTransport: Send + Sync {
    async fn send(&self, msg: OutboundEmail) -> Result<(), TransportError>;

    async fn send_detailed(&self, msg: OutboundEmail) -> Result<(), TransportFailure> {
        self.send(msg).await.map_err(TransportFailure::from)
    }
}

/// Injectable construction seam for the admin candidate test. Implementations
/// must return the exact transport Arc that the manager will return after a
/// successful send; production construction performs no network I/O.
pub trait SmtpTransportFactory: Send + Sync {
    fn build(&self, settings: &SmtpSettings, deadline: Duration) -> Arc<dyn SmtpTransport>;
}

/// Production factory: pinned lettre transport with the caller's whole-test
/// deadline applied to both lettre and its outer DNS/connect/send timeout.
#[derive(Debug, Default)]
pub struct LettreTransportFactory;

impl SmtpTransportFactory for LettreTransportFactory {
    fn build(&self, settings: &SmtpSettings, deadline: Duration) -> Arc<dyn SmtpTransport> {
        Arc::new(LettreTransport::from_settings(settings.clone()).with_deadline(deadline))
    }
}

struct PinnedInner {
    transport: lettre::AsyncSmtpTransport<lettre::Tokio1Executor>,
    ip: IpAddr,
}

/// Lazy pinned transport. Construction performs no network I/O. The first send
/// resolves and caches one validated IP; activation of a new settings snapshot
/// replaces the whole transport, while proven pre-send failures clear the pin.
pub struct LettreTransport {
    settings: SmtpSettings,
    resolver: Arc<dyn SmtpResolver>,
    root_certificates: Vec<Certificate>,
    deadline: Duration,
    cache: tokio::sync::Mutex<Option<Arc<PinnedInner>>>,
}

impl LettreTransport {
    #[must_use]
    pub fn from_settings(settings: SmtpSettings) -> Self {
        Self {
            settings,
            resolver: Arc::new(SystemResolver),
            root_certificates: Vec::new(),
            deadline: DEFAULT_SMTP_DEADLINE,
            cache: tokio::sync::Mutex::new(None),
        }
    }

    #[must_use]
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    #[must_use]
    pub fn with_resolver(mut self, resolver: Arc<dyn SmtpResolver>) -> Self {
        self.resolver = resolver;
        self
    }

    /// Test-only trust extension. Production uses `TlsParameters::new` and
    /// public roots; this path uses the required builder + add_root_certificate.
    #[must_use]
    pub fn with_root_certificate(mut self, certificate: Certificate) -> Self {
        self.root_certificates.push(certificate);
        self
    }

    #[must_use]
    pub fn settings(&self) -> &SmtpSettings {
        &self.settings
    }

    /// Current cached pin, exposed for proof that validated IP == connected IP.
    pub async fn pinned_ip(&self) -> Option<IpAddr> {
        self.cache.lock().await.as_ref().map(|inner| inner.ip)
    }

    fn tls_parameters(&self) -> Result<TlsParameters, TransportFailure> {
        let host = self.settings.host().to_string();
        if self.root_certificates.is_empty() {
            TlsParameters::new(host).map_err(|_| {
                TransportFailure::from_parts(
                    TransportError::Build,
                    FailurePhase::Build,
                    false,
                    None,
                )
            })
        } else {
            let mut builder = TlsParameters::builder(host);
            for certificate in &self.root_certificates {
                builder = builder.add_root_certificate(certificate.clone());
            }
            builder.build().map_err(|_| {
                TransportFailure::from_parts(
                    TransportError::Build,
                    FailurePhase::Build,
                    false,
                    None,
                )
            })
        }
    }

    async fn resolve_pinned(&self) -> Result<IpAddr, TransportFailure> {
        let resolver = self.resolver.clone();
        let host = self.settings.host().to_string();
        let port = self.settings.port();
        let allow_private = self.settings.allow_private();
        let addresses = tokio::task::spawn_blocking(move || resolver.resolve(&host, port))
            .await
            .map_err(|_| {
                TransportFailure::from_parts(
                    TransportError::Connect,
                    FailurePhase::Dns,
                    false,
                    None,
                )
            })?
            .map_err(|_| {
                TransportFailure::from_parts(
                    TransportError::Connect,
                    FailurePhase::Dns,
                    false,
                    None,
                )
            })?;
        let validated = validate_resolved(&addresses, allow_private).map_err(|_| {
            TransportFailure::from_parts(TransportError::Connect, FailurePhase::Policy, false, None)
        })?;
        validated.first().copied().ok_or_else(|| {
            TransportFailure::from_parts(TransportError::Connect, FailurePhase::Dns, false, None)
        })
    }

    fn build_pinned(&self, ip: IpAddr) -> Result<Arc<PinnedInner>, TransportFailure> {
        let tls = self.tls_parameters()?;
        let mut builder =
            lettre::AsyncSmtpTransport::<lettre::Tokio1Executor>::builder_dangerous(ip.to_string())
                .port(self.settings.port())
                .timeout(Some(self.deadline))
                .tls(Tls::Required(tls));
        if let (Some(username), Some(password)) =
            (self.settings.username(), self.settings.password())
        {
            builder = builder.credentials(Credentials::new(
                username.to_string(),
                password.expose().to_string(),
            ));
        }
        Ok(Arc::new(PinnedInner {
            transport: builder.build(),
            ip,
        }))
    }

    async fn send_message(&self, message: lettre::Message) -> Result<(), TransportFailure> {
        let mut cache = self.cache.lock().await;
        let inner = match cache.as_ref() {
            Some(inner) => inner.clone(),
            None => {
                // This await is inside the caller's whole-operation timeout.
                // If DNS expires, no builder, pin, connect or send is reached.
                let ip = self.resolve_pinned().await?;
                let inner = self.build_pinned(ip)?;
                *cache = Some(inner.clone());
                inner
            }
        };
        let result = inner
            .transport
            .send(message)
            .await
            .map(|_| ())
            .map_err(classify_lettre_error);
        if let Err(failure) = &result
            && failure.invalidates_pin()
        {
            *cache = None;
        }
        result
    }

    /// Detailed sanitized result for manager/admin decisions. The outer
    /// timeout covers cache wait, detached DNS, connect, STARTTLS, auth, DATA
    /// and the final response. Detached DNS may finish later without effect.
    pub async fn send_detailed(&self, msg: OutboundEmail) -> Result<(), TransportFailure> {
        let message =
            build_message(self.settings.sender(), &msg).map_err(TransportFailure::from)?;
        match tokio::time::timeout(self.deadline, self.send_message(message)).await {
            Ok(result) => result,
            Err(_) => Err(TransportFailure::from_parts(
                TransportError::Timeout,
                FailurePhase::Unknown,
                true,
                None,
            )),
        }
    }
}

fn classify_lettre_error(error: lettre::transport::smtp::Error) -> TransportFailure {
    // Extract only the numeric code, then drop the error and every raw source /
    // server response. Never format this lettre error into logs or artifacts.
    let smtp_code = error.status().map(u16::from);
    let class = if error.is_timeout() {
        TransportError::Timeout
    } else if error.is_response()
        || error.is_transient()
        || error.is_permanent()
        || error.is_client()
    {
        TransportError::Server
    } else {
        TransportError::Connect
    };
    let phase = if error.is_tls() {
        FailurePhase::StartTls
    } else {
        FailurePhase::Unknown
    };
    let outcome_unknown = phase == FailurePhase::Unknown && smtp_code.is_none();
    TransportFailure::from_parts(class, phase, outcome_unknown, smtp_code)
}

impl std::fmt::Debug for LettreTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LettreTransport")
            .field("host", &self.settings.host())
            .field("port", &self.settings.port())
            .field("sender", &self.settings.sender())
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl SmtpTransport for LettreTransport {
    async fn send(&self, msg: OutboundEmail) -> Result<(), TransportError> {
        LettreTransport::send_detailed(self, msg)
            .await
            .map_err(|failure| failure.class())
    }

    async fn send_detailed(&self, msg: OutboundEmail) -> Result<(), TransportFailure> {
        // Fully-qualified inherent call: dispatching through the trait here
        // would recurse instead of reaching the pinned lettre implementation.
        LettreTransport::send_detailed(self, msg).await
    }
}

/// Assemble the RFC 5322 message. Every failure maps to the sanitized Build
/// class; lettre's EmailError chain never rides the Result.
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

    fn settings() -> SmtpSettings {
        SmtpSettings::new(
            "smtp.example.com".into(),
            587,
            "book@example.com".into(),
            Some("book@example.com".into()),
            Some(SecretString::new("dummy".into())),
            false,
            true,
        )
        .unwrap()
    }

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

    #[test]
    fn transport_error_display_is_sanitized() {
        let errors = [
            TransportError::Connect,
            TransportError::Timeout,
            TransportError::Server,
            TransportError::Build,
            TransportError::NotConfigured,
        ];
        for err in &errors {
            let display = err.to_string();
            assert!(display.contains("smtp"));
            for forbidden in ["password", "secret", "@", "BEGIN:VCALENDAR", "hunter2"] {
                assert!(!display.contains(forbidden), "Display leaked {forbidden:?}");
            }
        }
    }

    #[test]
    fn lettre_transport_builds_without_network() {
        let _transport = LettreTransport::from_settings(settings());
    }

    #[test]
    fn build_message_rejects_invalid_addresses() {
        let mut msg = sample();
        msg.to = "not-an-email".to_string();
        let err = build_message("book@example.com", &msg).expect_err("bad `to` must fail");
        assert_eq!(err, TransportError::Build);
    }

    #[test]
    fn build_message_assembles_bodies_and_attachment() {
        let mut msg = sample();
        msg.cc = Some("ops@example.com".to_string());
        msg.attachment = Some(("invite.ics".to_string(), b"BEGIN:VCALENDAR".to_vec()));
        let message = build_message("book@example.com", &msg).expect("valid message builds");
        let raw = String::from_utf8(message.formatted()).expect("utf-8 message");
        assert!(raw.contains("Your booking"));
        assert!(raw.contains("<p>hello</p>"));
        assert!(raw.contains("hello"));
        assert!(raw.contains("ops@example.com"));
        assert!(raw.contains("invite.ics"));
        assert!(raw.contains("BEGIN:VCALENDAR"));
    }
}
