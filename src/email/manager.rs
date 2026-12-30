//! Hot-swappable SMTP snapshots (Phase 8 / D8).
//!
//! One clone freezes settings+transport together for a scheduler/cron pass.
//! Activation is an infallible in-memory swap after the DB commit; it is not
//! presented as a distributed DB+RAM transaction. An already-running pass may
//! finish on its old Arc snapshot, as documented in CONTEXT.md.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use async_trait::async_trait;

use crate::email::settings::SmtpSettings;
use crate::email::transport::{
    LettreTransport, LettreTransportFactory, OutboundEmail, SmtpTransport, SmtpTransportFactory,
    TransportError, TransportFailure,
};

#[derive(Clone)]
pub struct ManagerSnapshot {
    settings: Option<Arc<SmtpSettings>>,
    transport: Option<Arc<dyn SmtpTransport>>,
    /// Clone-shared drain parity; settings and transport remain separate Arcs.
    pass_turn: Arc<AtomicU64>,
}

impl ManagerSnapshot {
    #[must_use]
    pub fn unconfigured() -> Self {
        Self {
            settings: None,
            transport: None,
            pass_turn: Arc::new(AtomicU64::new(0)),
        }
    }

    #[must_use]
    pub fn from_settings(settings: SmtpSettings) -> Self {
        let transport = Arc::new(LettreTransport::from_settings(settings.clone()));
        Self::with_transport(settings, transport)
    }

    /// Activate the exact transport that was tested, not a rebuilt equivalent.
    #[must_use]
    pub fn with_transport(settings: SmtpSettings, transport: Arc<dyn SmtpTransport>) -> Self {
        Self {
            settings: Some(Arc::new(settings)),
            transport: Some(transport),
            pass_turn: Arc::new(AtomicU64::new(0)),
        }
    }

    #[must_use]
    pub fn settings(&self) -> Option<&SmtpSettings> {
        self.settings.as_deref()
    }

    /// Canonical addr-spec frozen with this snapshot. The drain uses this
    /// exact value for CalDAV ORGANIZER; LettreTransport is built from the
    /// same settings in `from_settings`, or is the exact transport tested
    /// for `with_transport`. No runtime config fallback is consulted.
    #[must_use]
    pub fn sender(&self) -> &str {
        self.settings().map_or("", SmtpSettings::sender)
    }

    /// Consume one drain-pass turn. Clones share this counter, so consecutive
    /// passes alternate sub-50 quota preference while preserving the same
    /// frozen settings+transport pair.
    pub(crate) fn next_pass_turn(&self) -> u64 {
        self.pass_turn.fetch_add(1, Ordering::Relaxed)
    }

    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.settings.is_some()
    }

    /// D9 guard evaluated before selection/claim. Missing, unverified or
    /// undecryptable settings never reach this true state.
    #[must_use]
    pub fn email_delivery_enabled(&self) -> bool {
        self.transport.is_some()
            && self
                .settings
                .as_deref()
                .is_some_and(SmtpSettings::delivery_verified)
    }
}

impl std::fmt::Debug for ManagerSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("ManagerSnapshot");
        debug.field("configured", &self.is_configured());
        if let Some(settings) = self.settings() {
            debug
                .field("sender", &settings.sender())
                .field("delivery_verified", &settings.delivery_verified());
        }
        debug.finish_non_exhaustive()
    }
}

#[async_trait]
impl SmtpTransport for ManagerSnapshot {
    async fn send(&self, msg: OutboundEmail) -> Result<(), TransportError> {
        match &self.transport {
            Some(transport) => transport.send(msg).await,
            None => Err(TransportError::NotConfigured),
        }
    }

    async fn send_detailed(&self, msg: OutboundEmail) -> Result<(), TransportFailure> {
        match &self.transport {
            Some(transport) => {
                // Dispatch once through the inner trait object, not back through
                // this snapshot's override.
                SmtpTransport::send_detailed(transport.as_ref(), msg).await
            }
            None => Err(TransportFailure::from(TransportError::NotConfigured)),
        }
    }
}

pub struct SmtpManager {
    current: RwLock<ManagerSnapshot>,
    admin_mutex: tokio::sync::Mutex<()>,
    transport_factory: Arc<dyn SmtpTransportFactory>,
}

impl SmtpManager {
    #[must_use]
    pub fn new(snapshot: ManagerSnapshot) -> Self {
        Self::with_transport_factory(snapshot, Arc::new(LettreTransportFactory))
    }

    /// Construct a manager with an injectable candidate-transport factory.
    /// Integration tests can return a fake Arc here; production uses `new` or
    /// `Default`, which select `LettreTransportFactory`.
    #[must_use]
    pub fn with_transport_factory(
        snapshot: ManagerSnapshot,
        transport_factory: Arc<dyn SmtpTransportFactory>,
    ) -> Self {
        Self {
            current: RwLock::new(snapshot),
            admin_mutex: tokio::sync::Mutex::new(()),
            transport_factory,
        }
    }

    fn read_current(&self) -> RwLockReadGuard<'_, ManagerSnapshot> {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_current(&self) -> RwLockWriteGuard<'_, ManagerSnapshot> {
        self.current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Freeze one coherent settings+transport pair for a complete pass.
    #[must_use]
    pub fn snapshot(&self) -> ManagerSnapshot {
        self.read_current().clone()
    }

    /// Infallible RAM swap. Callers own the preceding DB transaction and the
    /// shared admin mutex; no await or fallible operation occurs in this swap.
    /// Settings+transport come exclusively from the new snapshot; only the
    /// current generation's shared turn metadata carries across activation.
    pub fn activate(&self, mut snapshot: ManagerSnapshot) {
        let mut current = self.write_current();
        snapshot.pass_turn = Arc::clone(&current.pass_turn);
        *current = snapshot;
    }

    pub fn activate_settings(&self, settings: Option<SmtpSettings>) {
        self.activate(match settings {
            Some(settings) => ManagerSnapshot::from_settings(settings),
            None => ManagerSnapshot::unconfigured(),
        });
    }

    /// Build and test a candidate without changing the active snapshot. On
    /// success, the returned Arc is the exact transport that sent `msg`; the
    /// caller can persist verified settings and then activate
    /// `ManagerSnapshot::with_transport(settings, transport)`.
    ///
    /// The caller must hold `admin_lock` across this test, the DB transaction
    /// and activation so test-save cannot race clear-auth/clear. This method
    /// deliberately does not take that lock itself or persist any settings.
    /// Production factory construction is synchronous and performs no network
    /// I/O. The deadline covers the complete send future; detailed failures
    /// stay sanitized and expiry maps to `TransportError::Timeout`.
    pub async fn test_candidate(
        &self,
        settings: &SmtpSettings,
        msg: OutboundEmail,
        deadline: Duration,
    ) -> Result<Arc<dyn SmtpTransport>, TransportFailure> {
        let transport = self.transport_factory.build(settings, deadline);
        let result = tokio::time::timeout(
            deadline,
            SmtpTransport::send_detailed(transport.as_ref(), msg),
        )
        .await;
        match result {
            Ok(Ok(())) => Ok(transport),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(TransportFailure::from(TransportError::Timeout)),
        }
    }

    /// Shared by test-save, clear-auth and clear in task 08-05.
    pub async fn admin_lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.admin_mutex.lock().await
    }
}

impl Default for SmtpManager {
    fn default() -> Self {
        Self::new(ManagerSnapshot::unconfigured())
    }
}

impl std::fmt::Debug for SmtpManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SmtpManager")
            .field(&self.snapshot())
            .finish()
    }
}
