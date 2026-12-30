use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bookie::email::manager::{ManagerSnapshot, SmtpManager};
use bookie::email::settings::SmtpSettings;
use bookie::email::transport::{
    FailurePhase, LettreTransport, OutboundEmail, SmtpResolver, SmtpTransport, TransportError,
};
use bookie::secrets::SecretString;
use lettre::transport::smtp::client::Certificate;
use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

const RAW_SERVER_SECRET: &str = "RAW-SERVER-SECRET-9f27";
const SYNTHETIC_PASSWORD: &str = "synthetic-smtp-runtime-password";

struct TestCertificate {
    pem: String,
    config: Arc<rustls::ServerConfig>,
}

fn certificate(names: &[&str]) -> TestCertificate {
    let CertifiedKey { cert, signing_key } = generate_simple_self_signed(
        names
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<String>>(),
    )
    .unwrap();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(signing_key.serialize_der()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key)
        .unwrap();
    TestCertificate {
        pem: cert.pem(),
        config: Arc::new(config),
    }
}

#[derive(Debug, Default)]
struct ServerState {
    connections: AtomicUsize,
    auth_seen: AtomicBool,
    mail_seen: AtomicBool,
    data_seen: AtomicBool,
    destination_addresses: Mutex<Vec<IpAddr>>,
    messages: Mutex<Vec<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Behavior {
    Accept,
    RejectFinal,
    StallAfterData,
    NoStartTls,
}

struct TestServer {
    addr: std::net::SocketAddr,
    state: Arc<ServerState>,
    stop: Arc<AtomicBool>,
    accept_thread: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(certificate: &TestCertificate, behavior: Behavior) -> Self {
        Self::start_on("127.0.0.1", 0, certificate, behavior)
    }

    fn start_on(host: &str, port: u16, certificate: &TestCertificate, behavior: Behavior) -> Self {
        let listener = TcpListener::bind((host, port)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(ServerState::default());
        let stop = Arc::new(AtomicBool::new(false));
        let thread_state = state.clone();
        let thread_stop = stop.clone();
        let config = certificate.config.clone();
        let accept_thread = std::thread::spawn(move || {
            while !thread_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        thread_state.connections.fetch_add(1, Ordering::SeqCst);
                        if let Ok(local) = stream.local_addr() {
                            thread_state
                                .destination_addresses
                                .lock()
                                .unwrap()
                                .push(local.ip());
                        }
                        let state = thread_state.clone();
                        let config = config.clone();
                        std::thread::spawn(move || {
                            handle_connection(stream, config, state, behavior)
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            state,
            stop,
            accept_thread: Some(accept_thread),
        }
    }

    fn port(&self) -> u16 {
        self.addr.port()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        TcpStream::connect(self.addr).ok();
        if let Some(thread) = self.accept_thread.take() {
            thread.join().ok();
        }
    }
}

fn command<S: Read>(reader: &mut BufReader<S>) -> std::io::Result<String> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    Ok(line)
}

fn reply<S: Write>(reader: &mut BufReader<S>, response: &str) -> std::io::Result<()> {
    reader.get_mut().write_all(response.as_bytes())?;
    reader.get_mut().flush()
}

fn handle_connection(
    stream: TcpStream,
    config: Arc<rustls::ServerConfig>,
    state: Arc<ServerState>,
    behavior: Behavior,
) {
    try_handle_connection(stream, config, state, behavior).ok();
}

fn try_handle_connection(
    stream: TcpStream,
    config: Arc<rustls::ServerConfig>,
    state: Arc<ServerState>,
    behavior: Behavior,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream);
    reply(&mut reader, "220 localhost ESMTP synthetic\r\n")?;
    let ehlo = command(&mut reader)?;
    if !ehlo.to_ascii_uppercase().starts_with("EHLO") {
        return Ok(());
    }
    if behavior == Behavior::NoStartTls {
        reply(&mut reader, "250 localhost\r\n")?;
        return Ok(());
    }
    reply(&mut reader, "250-localhost\r\n250 STARTTLS\r\n")?;
    let starttls = command(&mut reader)?;
    if !starttls.to_ascii_uppercase().starts_with("STARTTLS") {
        return Ok(());
    }
    reply(&mut reader, "220 2.0.0 Ready to start TLS\r\n")?;
    if !reader.buffer().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "synthetic STARTTLS buffering violation",
        ));
    }
    let stream = reader.into_inner();
    let connection = rustls::ServerConnection::new(config).map_err(std::io::Error::other)?;
    let tls = rustls::StreamOwned::new(connection, stream);
    let mut reader = BufReader::new(tls);
    handle_tls(&mut reader, state, behavior)
}

fn handle_tls<S: Read + Write>(
    reader: &mut BufReader<S>,
    state: Arc<ServerState>,
    behavior: Behavior,
) -> std::io::Result<()> {
    let ehlo = command(reader)?;
    if !ehlo.to_ascii_uppercase().starts_with("EHLO") {
        return Ok(());
    }
    reply(reader, "250-localhost\r\n250 AUTH PLAIN\r\n")?;
    loop {
        let line = command(reader)?;
        if line.is_empty() {
            return Ok(());
        }
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("AUTH PLAIN") {
            state.auth_seen.store(true, Ordering::SeqCst);
            reply(reader, "235 2.7.0 Accepted\r\n")?;
        } else if upper.starts_with("MAIL FROM") {
            state.mail_seen.store(true, Ordering::SeqCst);
            reply(reader, "250 2.1.0 Ok\r\n")?;
        } else if upper.starts_with("RCPT TO") {
            reply(reader, "250 2.1.5 Ok\r\n")?;
        } else if upper.starts_with("DATA") {
            state.data_seen.store(true, Ordering::SeqCst);
            reply(reader, "354 End data with <CR><LF>.<CR><LF>\r\n")?;
            let mut message = String::new();
            loop {
                let data_line = command(reader)?;
                if data_line.is_empty() || data_line == ".\r\n" || data_line == ".\n" {
                    break;
                }
                message.push_str(&data_line);
            }
            state.messages.lock().unwrap().push(message);
            match behavior {
                Behavior::Accept => {
                    reply(reader, "250 2.0.0 queued as synthetic\r\n")?;
                }
                Behavior::RejectFinal => {
                    reply(
                        reader,
                        &format!("550 5.1.0 synthetic rejection {RAW_SERVER_SECRET}\r\n"),
                    )?;
                    return Ok(());
                }
                Behavior::StallAfterData => {
                    std::thread::sleep(Duration::from_millis(1_000));
                    reply(reader, "250 2.0.0 late synthetic response\r\n")?;
                    return Ok(());
                }
                Behavior::NoStartTls => unreachable!(),
            }
        } else if upper.starts_with("QUIT") {
            reply(reader, "221 2.0.0 Bye\r\n")?;
            return Ok(());
        } else {
            reply(reader, "250 2.0.0 Ok\r\n")?;
        }
    }
}

struct FixedResolver {
    addresses: Vec<IpAddr>,
    delay: Duration,
    calls: AtomicUsize,
}

impl FixedResolver {
    fn new(addresses: Vec<IpAddr>) -> Self {
        Self {
            addresses,
            delay: Duration::ZERO,
            calls: AtomicUsize::new(0),
        }
    }

    fn delayed(addresses: Vec<IpAddr>, delay: Duration) -> Self {
        Self {
            addresses,
            delay,
            calls: AtomicUsize::new(0),
        }
    }
}

impl SmtpResolver for FixedResolver {
    fn resolve(&self, _host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        Ok(self.addresses.clone())
    }
}

fn settings(port: u16, auth: bool, allow_private: bool) -> SmtpSettings {
    let (username, password) = if auth {
        (
            Some("synthetic-user".to_string()),
            Some(SecretString::new(SYNTHETIC_PASSWORD.to_string())),
        )
    } else {
        (None, None)
    };
    SmtpSettings::new(
        "localhost".into(),
        port,
        "book@example.com".into(),
        username,
        password,
        allow_private,
        true,
    )
    .unwrap()
}

fn message() -> OutboundEmail {
    OutboundEmail {
        to: "book@example.com".into(),
        cc: None,
        subject: "Bookie synthetic runtime test".into(),
        html: "<p>synthetic</p>".into(),
        text: "synthetic".into(),
        attachment: None,
    }
}

fn local_transport(
    server: &TestServer,
    certificate: &TestCertificate,
    resolver: Arc<FixedResolver>,
    deadline: Duration,
    auth: bool,
) -> LettreTransport {
    LettreTransport::from_settings(settings(server.port(), auth, true))
        .with_resolver(resolver)
        .with_root_certificate(Certificate::from_pem(certificate.pem.as_bytes()).unwrap())
        .with_deadline(deadline)
}

#[tokio::test]
async fn starttls_success_uses_original_hostname_and_caches_validated_ip() {
    let certificate = certificate(&["localhost"]);
    let server = TestServer::start(&certificate, Behavior::Accept);
    let resolver = Arc::new(FixedResolver::new(vec!["127.0.0.1".parse().unwrap()]));
    let transport = local_transport(
        &server,
        &certificate,
        resolver.clone(),
        Duration::from_secs(2),
        true,
    );

    SmtpTransport::send_detailed(&transport, message())
        .await
        .unwrap();
    assert_eq!(
        transport.pinned_ip().await,
        Some("127.0.0.1".parse().unwrap())
    );
    assert!(server.state.auth_seen.load(Ordering::SeqCst));
    assert!(server.state.mail_seen.load(Ordering::SeqCst));
    assert!(server.state.data_seen.load(Ordering::SeqCst));
    assert_eq!(server.state.messages.lock().unwrap().len(), 1);

    SmtpTransport::send_detailed(&transport, message())
        .await
        .unwrap();
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1, "DNS is cached");
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 2);
    assert_eq!(server.state.messages.lock().unwrap().len(), 2);
    {
        let destinations = server.state.destination_addresses.lock().unwrap();
        assert_eq!(destinations.len(), 2);
        assert!(
            destinations
                .iter()
                .all(|address| *address == "127.0.0.1".parse::<IpAddr>().unwrap()),
            "socket destination must equal the validated pinned IP"
        );
    }
    assert_eq!(
        transport.pinned_ip().await,
        Some("127.0.0.1".parse().unwrap())
    );
}

#[tokio::test]
async fn wrong_host_and_untrusted_certificates_fail_before_auth() {
    for (certificate_names, trust_certificate) in
        [(vec!["other.example"], true), (vec!["localhost"], false)]
    {
        let certificate = certificate(&certificate_names);
        let server = TestServer::start(&certificate, Behavior::Accept);
        let resolver = Arc::new(FixedResolver::new(vec!["127.0.0.1".parse().unwrap()]));
        let transport = LettreTransport::from_settings(settings(server.port(), true, true))
            .with_resolver(resolver)
            .with_deadline(Duration::from_secs(2));
        let transport = if trust_certificate {
            transport
                .with_root_certificate(Certificate::from_pem(certificate.pem.as_bytes()).unwrap())
        } else {
            transport
        };

        let error = SmtpTransport::send_detailed(&transport, message())
            .await
            .unwrap_err();
        // lettre 0.11.26 wraps these verification failures without exposing
        // their phase. The approved arbitration forbids guessing STARTTLS.
        assert_eq!(error.phase(), FailurePhase::Unknown);
        assert!(error.outcome_unknown());
        assert!(!error.invalidates_pin());
        assert_eq!(error.smtp_code(), None);
        assert_eq!(
            transport.pinned_ip().await,
            Some("127.0.0.1".parse().unwrap()),
            "an uncertain outcome must not trigger a cross-IP retry"
        );
        assert!(!server.state.auth_seen.load(Ordering::SeqCst));
        assert!(!server.state.mail_seen.load(Ordering::SeqCst));
        assert!(!format!("{error:?}").contains(SYNTHETIC_PASSWORD));
    }
}

#[tokio::test]
async fn final_smtp_rejection_keeps_only_numeric_code_and_never_retries() {
    let certificate = certificate(&["localhost"]);
    let server = TestServer::start(&certificate, Behavior::RejectFinal);
    let resolver = Arc::new(FixedResolver::new(vec!["127.0.0.1".parse().unwrap()]));
    let transport = local_transport(
        &server,
        &certificate,
        resolver,
        Duration::from_secs(2),
        true,
    );

    let error = SmtpTransport::send_detailed(&transport, message())
        .await
        .unwrap_err();
    assert_eq!(error.class(), TransportError::Server);
    assert_eq!(error.phase(), FailurePhase::Unknown);
    assert!(
        !error.outcome_unknown(),
        "a final 550 is an explicit rejection"
    );
    assert_eq!(error.smtp_code(), Some(550));
    assert!(!error.to_string().contains(RAW_SERVER_SECRET));
    assert!(!format!("{error:?}").contains(RAW_SERVER_SECRET));
    assert!(!format!("{error:?}").contains(SYNTHETIC_PASSWORD));
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 1);
    assert_eq!(
        transport.pinned_ip().await,
        Some("127.0.0.1".parse().unwrap())
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stalled_after_data_is_unknown_and_does_not_retry_cross_ip() {
    let certificate = certificate(&["localhost"]);
    let server = TestServer::start(&certificate, Behavior::StallAfterData);
    let alternate =
        TestServer::start_on("127.0.0.2", server.port(), &certificate, Behavior::Accept);
    let resolver = Arc::new(FixedResolver::new(vec![
        "127.0.0.1".parse().unwrap(),
        "127.0.0.2".parse().unwrap(),
    ]));
    let transport = local_transport(
        &server,
        &certificate,
        resolver,
        Duration::from_millis(500),
        true,
    );

    let error = SmtpTransport::send_detailed(&transport, message())
        .await
        .unwrap_err();
    assert_eq!(error.class(), TransportError::Timeout);
    assert_eq!(error.phase(), FailurePhase::Unknown);
    assert!(error.outcome_unknown());
    assert_eq!(error.smtp_code(), None);
    assert!(server.state.data_seen.load(Ordering::SeqCst));
    assert_eq!(
        transport.pinned_ip().await,
        Some("127.0.0.1".parse().unwrap())
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 1);
    assert_eq!(
        alternate.state.connections.load(Ordering::SeqCst),
        0,
        "an ambiguous outcome must never retry the second resolved IP"
    );
}

#[tokio::test]
async fn dns_deadline_has_zero_connection_after_detached_resolver_finishes() {
    let certificate = certificate(&["localhost"]);
    let server = TestServer::start(&certificate, Behavior::Accept);
    let resolver = Arc::new(FixedResolver::delayed(
        vec!["127.0.0.1".parse().unwrap()],
        Duration::from_millis(150),
    ));
    let transport = local_transport(
        &server,
        &certificate,
        resolver.clone(),
        Duration::from_millis(30),
        true,
    );

    let error = SmtpTransport::send_detailed(&transport, message())
        .await
        .unwrap_err();
    assert_eq!(error.class(), TransportError::Timeout);
    assert!(error.outcome_unknown());
    assert_eq!(transport.pinned_ip().await, None);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 0);
    assert_eq!(transport.pinned_ip().await, None);
}

#[tokio::test]
async fn mixed_dns_policy_failure_happens_before_connect() {
    let certificate = certificate(&["localhost"]);
    let server = TestServer::start(&certificate, Behavior::Accept);
    let resolver = Arc::new(FixedResolver::new(vec![
        "8.8.8.8".parse().unwrap(),
        "127.0.0.1".parse().unwrap(),
    ]));
    let transport = LettreTransport::from_settings(settings(server.port(), true, false))
        .with_resolver(resolver)
        .with_root_certificate(Certificate::from_pem(certificate.pem.as_bytes()).unwrap())
        .with_deadline(Duration::from_secs(2));

    let error = SmtpTransport::send_detailed(&transport, message())
        .await
        .unwrap_err();
    assert_eq!(error.phase(), FailurePhase::Policy);
    assert!(!error.outcome_unknown());
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 0);
    assert_eq!(transport.pinned_ip().await, None);
}

#[tokio::test]
async fn starttls_is_required_and_no_credentials_or_mail_go_plaintext() {
    let certificate = certificate(&["localhost"]);
    let server = TestServer::start(&certificate, Behavior::NoStartTls);
    let resolver = Arc::new(FixedResolver::new(vec!["127.0.0.1".parse().unwrap()]));
    let transport = local_transport(
        &server,
        &certificate,
        resolver,
        Duration::from_secs(2),
        true,
    );

    SmtpTransport::send_detailed(&transport, message())
        .await
        .unwrap_err();
    assert!(!server.state.auth_seen.load(Ordering::SeqCst));
    assert!(!server.state.mail_seen.load(Ordering::SeqCst));
    assert!(!server.state.data_seen.load(Ordering::SeqCst));
    assert_eq!(server.state.connections.load(Ordering::SeqCst), 1);
}

#[derive(Default)]
struct RecordingTransport {
    sends: AtomicUsize,
}

#[async_trait::async_trait]
impl SmtpTransport for RecordingTransport {
    async fn send(&self, _msg: OutboundEmail) -> Result<(), TransportError> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn manager_freezes_exact_snapshots_swaps_infallibly_and_serializes_admin() {
    let manager = Arc::new(SmtpManager::default());
    let fake = Arc::new(RecordingTransport::default());
    let first = settings(587, false, true);
    let snapshot = ManagerSnapshot::with_transport(first.clone(), fake.clone());
    manager.activate(snapshot);
    let frozen = manager.snapshot();

    let second = SmtpSettings::new(
        "other.example.com".into(),
        2525,
        "other@example.com".into(),
        None,
        None,
        false,
        false,
    )
    .unwrap();
    manager.activate_settings(Some(second));
    assert_eq!(frozen.settings().unwrap(), &first);
    assert_eq!(
        manager.snapshot().settings().unwrap().sender(),
        "other@example.com"
    );
    frozen.send(message()).await.unwrap();
    assert_eq!(fake.sends.load(Ordering::SeqCst), 1);

    // ManagerSnapshot delegates to the inner transport's default detailed
    // method; RecordingTransport still implements only the original `send`.
    frozen.send_detailed(message()).await.unwrap();
    assert_eq!(fake.sends.load(Ordering::SeqCst), 2);

    manager.activate(ManagerSnapshot::unconfigured());
    assert!(!manager.snapshot().is_configured());
    assert_eq!(
        manager.snapshot().send(message()).await.unwrap_err(),
        TransportError::NotConfigured
    );
    let failure = manager
        .snapshot()
        .send_detailed(message())
        .await
        .unwrap_err();
    assert_eq!(failure.class(), TransportError::NotConfigured);
    assert_eq!(failure.phase(), FailurePhase::Unknown);
    assert!(!failure.outcome_unknown());

    let guard = manager.admin_lock().await;
    let cloned = manager.clone();
    let task = tokio::spawn(async move {
        let _guard = cloned.admin_lock().await;
    });
    tokio::task::yield_now().await;
    assert!(
        !task.is_finished(),
        "admin mutex must exclude a second operation"
    );
    drop(guard);
    task.await.unwrap();
}
