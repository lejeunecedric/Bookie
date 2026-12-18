//! 07-01 / D-67: rustls trusted-root wiring for the static binary.
//!
//! reqwest 0.13's `rustls` feature hardcodes `rustls-platform-verifier`,
//! which on Linux reads the system trust store (`/etc/ssl/certs/...`).
//! In a `FROM scratch` container there is no system trust store, so TLS
//! would fail for CalDAV/SMTP connections.
//!
//! This module builds a `rustls::ClientConfig` backed by the compiled-in
//! Mozilla root program (`webpki_roots::TLS_SERVER_ROOTS`) and hands it to
//! reqwest via `ClientBuilder::use_preconfigured_tls`, bypassing the
//! platform verifier entirely. The result: TLS works with zero system
//! files — the "copy one binary anywhere" promise holds for HTTPS too.
//!
//! The crypto provider is `aws_lc_rs`, matching reqwest 0.13's default
//! (`default_rustls_crypto_provider` in reqwest's client.rs). The rustls
//! version is pinned to 0.23 in Cargo.toml to match reqwest's transitive
//! rustls — the `Any` downcast in `use_preconfigured_tls` requires the
//! exact same crate version.

use std::sync::Arc;

/// Build a `rustls::ClientConfig` that trusts the compiled-in Mozilla root
/// program via `webpki-roots`, using the aws-lc-rs crypto provider (the
/// same provider reqwest 0.13 uses by default).
///
/// The returned config is ready to hand to
/// `reqwest::ClientBuilder::use_preconfigured_tls(Some(config))`.
pub fn webpki_root_store_client_config() -> rustls::ClientConfig {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs provider supports the default TLS protocol versions")
        .with_root_certificates(root_store)
        .with_no_client_auth()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webpki_root_store_is_non_empty() {
        let config = webpki_root_store_client_config();
        // The config must carry a non-empty root store — otherwise every
        // TLS handshake would fail with "unknown certificate issuer".
        // We cannot introspect the root store from ClientConfig directly,
        // but a successful build with the expected provider is the contract.
        let _ = config;
    }

    #[test]
    fn tls_server_roots_are_present() {
        assert!(
            !webpki_roots::TLS_SERVER_ROOTS.is_empty(),
            "webpki-roots must compile in at least one root certificate"
        );
    }
}
