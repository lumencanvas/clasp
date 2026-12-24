//! The process-wide rustls crypto provider.
//!
//! rustls picks a process default from its crate features only when exactly
//! one provider is compiled in. A build with QUIC (aws-lc-rs) and WebRTC or
//! NATS (ring, through dtls and async-nats) has both, and a library that
//! builds a rustls config without naming a provider (dtls on every WebRTC
//! handshake, async-nats for NATS over TLS) then panics.

/// Make aws-lc-rs the process default rustls crypto provider, unless one is
/// installed already. Call it before anything builds a rustls config; the
/// WebRTC transport calls it for itself.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}
