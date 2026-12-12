//! MQTT over TLS (MQTTS). MQTT clients send their token as the password, so
//! an MQTT listener on an untrusted network needs TLS.

use std::fs::File;
use std::io::BufReader;
use std::sync::Arc;

use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{self, ServerConfig};
use tokio_rustls::TlsAcceptor;

use super::TlsConfig;
use crate::error::{Result, RouterError};

/// Build a TLS acceptor from PEM certificate chain and private key files.
pub(super) fn acceptor(config: &TlsConfig) -> Result<TlsAcceptor> {
    let certs = read_certs(&config.cert_path)?;
    let key = read_key(&config.key_path)?;
    // ring: deprecated in rustls 0.23.49 for lacking post-quantum key
    // exchange, still sound; aws-lc-rs is tracked in the plan.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| tls_error(format!("TLS setup: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| tls_error(format!("TLS certificate or key: {e}")))?;
    Ok(TlsAcceptor::from(Arc::new(server)))
}

fn read_certs(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let file = File::open(path).map_err(|e| tls_error(format!("{path}: {e}")))?;
    let certs: Vec<_> = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| tls_error(format!("{path}: {e}")))?;
    if certs.is_empty() {
        return Err(tls_error(format!("{path}: no PEM certificate")));
    }
    Ok(certs)
}

fn read_key(path: &str) -> Result<PrivateKeyDer<'static>> {
    let file = File::open(path).map_err(|e| tls_error(format!("{path}: {e}")))?;
    rustls_pemfile::private_key(&mut BufReader::new(file))
        .map_err(|e| tls_error(format!("{path}: {e}")))?
        .ok_or_else(|| tls_error(format!("{path}: no PEM private key")))
}

fn tls_error(message: String) -> RouterError {
    RouterError::Config(message)
}
