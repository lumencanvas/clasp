//! The TLS config for `--ws-tls`: WebSocket over TLS from `--cert` and
//! `--key`, on rustls with aws-lc-rs.
//!
//! The files are read again when they change, checked once a minute, so a
//! certificate renewed by certbot or acme.sh is served to new connections
//! without a restart. Connections already open keep the session they have.
//! A renewal that does not load (a key that does not match its
//! certificate, a file half written) is logged and the certificate in use
//! is kept; it is tried again on the next check.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use clasp_router::rustls;
use rustls::crypto::CryptoProvider;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

use crate::config::RelayConfig;

/// How often the certificate and key files are checked for a change.
const CHECK_EVERY: Duration = Duration::from_secs(60);

/// A server config from the PEM certificate chain and private key the
/// relay was given, and the files behind it. Session tickets are on, so a
/// client that reconnects resumes its TLS session instead of a full
/// handshake; ALPN offers HTTP/1.1, the only protocol a WebSocket upgrade
/// runs over.
pub(super) fn server_config(
    config: &RelayConfig,
) -> Result<(Arc<rustls::ServerConfig>, Arc<CertFiles>)> {
    let (Some(cert), Some(key)) = (&config.cert, &config.key) else {
        anyhow::bail!("--ws-tls needs --cert and --key");
    };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let files = Arc::new(CertFiles::load(
        cert.clone(),
        key.clone(),
        provider.clone(),
    )?);
    let mut server = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_cert_resolver(files.clone());
    server.ticketer = rustls::crypto::aws_lc_rs::Ticketer::new()?;
    server.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((Arc::new(server), files))
}

/// Check the files every [`CHECK_EVERY`] for as long as the relay runs.
pub(super) fn spawn_reload(files: Arc<CertFiles>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(CHECK_EVERY);
        tick.tick().await;
        loop {
            tick.tick().await;
            let checked = {
                let files = files.clone();
                tokio::task::spawn_blocking(move || files.reload_if_changed()).await
            };
            match checked {
                Ok(Ok(true)) => tracing::info!(
                    "WebSocket TLS: loaded the renewed certificate from {}",
                    files.cert.display()
                ),
                Ok(Ok(false)) => {}
                Ok(Err(e)) => tracing::warn!(
                    "WebSocket TLS: {} changed but does not load, keeping the certificate in use: {e:#}",
                    files.cert.display()
                ),
                Err(e) => tracing::warn!("WebSocket TLS: certificate check failed: {e}"),
            }
        }
    });
}

/// The certificate and key files and what was last loaded from them.
#[derive(Debug)]
pub(super) struct CertFiles {
    cert: PathBuf,
    key: PathBuf,
    provider: Arc<CryptoProvider>,
    current: std::sync::RwLock<Arc<CertifiedKey>>,
    /// The files' modification times and sizes when they were last read.
    read: std::sync::Mutex<Stamp>,
}

type Stamp = [Option<(SystemTime, u64)>; 2];

impl CertFiles {
    fn load(cert: PathBuf, key: PathBuf, provider: Arc<CryptoProvider>) -> Result<Self> {
        let read = stamp(&cert, &key);
        let current = certified_key(&cert, &key, &provider)?;
        Ok(Self {
            cert,
            key,
            provider,
            current: std::sync::RwLock::new(Arc::new(current)),
            read: std::sync::Mutex::new(read),
        })
    }

    /// Read the files again if either changed since they were last read.
    /// True when a new certificate is in use.
    pub(super) fn reload_if_changed(&self) -> Result<bool> {
        let now = stamp(&self.cert, &self.key);
        if *self.read.lock().unwrap_or_else(|e| e.into_inner()) == now {
            return Ok(false);
        }
        // On failure the stamp stays, so the next check tries again: a
        // renewal may have written the certificate before the key.
        let loaded = certified_key(&self.cert, &self.key, &self.provider)?;
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(loaded);
        *self.read.lock().unwrap_or_else(|e| e.into_inner()) = now;
        Ok(true)
    }
}

impl ResolvesServerCert for CertFiles {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(
            self.current
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        )
    }
}

fn stamp(cert: &std::path::Path, key: &std::path::Path) -> Stamp {
    let one = |path: &std::path::Path| {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    };
    [one(cert), one(key)]
}

/// The chain and key in the PEM files, checked to belong together.
fn certified_key(
    cert_path: &std::path::Path,
    key_path: &std::path::Path,
    provider: &CryptoProvider,
) -> Result<CertifiedKey> {
    let cert_pem = std::fs::read(cert_path)
        .with_context(|| format!("reading --cert {}", cert_path.display()))?;
    let key_pem =
        std::fs::read(key_path).with_context(|| format!("reading --key {}", key_path.display()))?;
    let chain = rustls_pemfile::certs(&mut cert_pem.as_slice())
        .collect::<Result<Vec<_>, _>>()
        .context("parsing --cert")?;
    if chain.is_empty() {
        anyhow::bail!("no certificate in --cert {}", cert_path.display());
    }
    let key = rustls_pemfile::private_key(&mut key_pem.as_slice())
        .context("parsing --key")?
        .ok_or_else(|| anyhow::anyhow!("no private key in --key {}", key_path.display()))?;
    CertifiedKey::from_der(chain, key, provider)
        .context("--cert and --key do not make a usable TLS identity")
}

#[cfg(test)]
#[path = "ws_tls_tests.rs"]
mod tests;
