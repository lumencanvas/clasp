//! The process-wide rustls crypto provider.

/// Make aws-lc-rs the process default rustls crypto provider, unless one is
/// installed already. A relay built with NATS has two providers compiled in
/// (aws-lc-rs and ring), so rustls cannot pick one from its features, and a
/// library that builds a config without naming one (async-nats for NATS over
/// TLS) panics. The relay calls this first thing.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}
