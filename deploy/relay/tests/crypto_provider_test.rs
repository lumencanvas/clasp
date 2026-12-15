//! A relay built with NATS has two rustls crypto providers (aws-lc-rs from
//! QUIC and TLS, ring from async-nats), so rustls cannot pick one from its
//! features. async-nats builds its TLS config without naming one, so a relay
//! connecting to NATS over TLS panicked at startup.
#![cfg(feature = "nats")]

// async-nats calls exactly this (deprecated where the provider is ambiguous).
#[allow(deprecated)]
#[test]
fn a_rustls_config_builds_without_naming_a_provider() {
    clasp_relay::crypto::install_crypto_provider();
    let _ = clasp_bus::async_nats::rustls::ClientConfig::builder();
}
