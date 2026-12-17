//! Connecting the cross-pod signal bus at startup.
//!
//! Pods and the NATS server often start together (a deploy, a cluster
//! restart), so a server that is not up yet is waited for, for a while,
//! instead of failing the relay at once.

use crate::config::{redact_url, RelayConfig};
use anyhow::{Context, Result};
use clasp_bus::{InboundSignal, NatsSignalBus};
use std::time::Duration;
use tokio::sync::mpsc;

/// How long startup keeps trying to reach NATS before it gives up.
pub const FIRST_CONNECT_WAIT: Duration = Duration::from_secs(60);

/// Longest pause between two connect attempts.
const MAX_RETRY_DELAY: Duration = Duration::from_secs(5);

/// How often the NATS client pings the server. Two pings unanswered and it
/// drops the connection and reconnects, so a connection that went silent
/// (packets dropped, not refused) is found in 10 to 15 s. The client's own
/// default of 60 s took nearly two minutes, and until then the pod took the
/// bus for up and missed every cross-pod signal.
const PING_INTERVAL: Duration = Duration::from_secs(5);

/// Connect the signal bus to `url` (one server or a comma-separated seed
/// list), trying again with growing pauses until `wait` has passed. A bad
/// flag, such as a missing credentials file, fails at once.
pub async fn connect(
    config: &RelayConfig,
    url: &str,
    pod_id: &str,
    wait: Duration,
) -> Result<(NatsSignalBus, mpsc::Receiver<InboundSignal>)> {
    let deadline = tokio::time::Instant::now() + wait;
    let mut delay = Duration::from_millis(250);
    loop {
        let options = connect_options(config, pod_id).await?;
        let error = match NatsSignalBus::connect_with_options(
            url,
            pod_id.to_string(),
            options,
            NatsSignalBus::DEFAULT_INBOUND_CAPACITY,
        )
        .await
        {
            Ok(connected) => return Ok(connected),
            Err(e) => e,
        };
        if tokio::time::Instant::now() + delay > deadline {
            return Err(error)
                .with_context(|| format!("Failed to connect to NATS at {}", redact_url(url)));
        }
        tracing::warn!(
            "NATS at {} not reachable ({}); trying again in {:?}",
            redact_url(url),
            error,
            delay
        );
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(MAX_RETRY_DELAY);
    }
}

/// Build the NATS client options from the `--nats-*` flags. The connection is
/// named after the pod id so it can be told apart in NATS monitoring.
async fn connect_options(
    config: &RelayConfig,
    pod_id: &str,
) -> Result<clasp_bus::async_nats::ConnectOptions> {
    let mut options = clasp_bus::async_nats::ConnectOptions::new()
        .name(pod_id)
        .ping_interval(PING_INTERVAL);

    // The NATS client ignores credentials written into the URL, so they are
    // passed on here. Validation has already refused them next to a flag.
    let url_credentials = config
        .nats_url
        .as_deref()
        .and_then(crate::config::nats_url_credentials);

    if let Some((user, password)) = url_credentials {
        options = match password {
            Some(password) => options.user_and_password(user, password),
            None => options.token(user),
        };
    } else if let (Some(user), Some(password)) = (&config.nats_user, &config.nats_password) {
        options = options.user_and_password(user.clone(), password.clone());
    } else if let Some(ref token) = config.nats_token {
        options = options.token(token.clone());
    } else if let Some(ref creds) = config.nats_creds {
        options = options
            .credentials_file(creds)
            .await
            .with_context(|| format!("Failed to read NATS credentials file {}", creds.display()))?;
    }

    if let Some(ref ca) = config.nats_tls_ca {
        if !ca.is_file() {
            anyhow::bail!("NATS CA certificate file {} not found", ca.display());
        }
        options = options.add_root_certificates(ca.clone());
    }
    if config.nats_require_tls {
        options = options.require_tls(true);
    }

    Ok(options)
}
