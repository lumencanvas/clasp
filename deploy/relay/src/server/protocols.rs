//! The listeners the relay serves (WebSocket, QUIC, MQTT, OSC) and the
//! startup banner that describes them.

#[cfg(feature = "quic")]
use std::net::SocketAddr;

use anyhow::Result;
use clasp_router::{MultiProtocolConfig, Router};

use crate::config::{redact_url, RelayConfig};

/// Smallest `--max-queued-bytes`: below it one large snapshot chunk would
/// not fit.
#[cfg(feature = "websocket")]
const MIN_QUEUED_BYTES: usize = 64 * 1024;

/// Smallest `--max-queued-messages`.
#[cfg(feature = "websocket")]
const MIN_QUEUED_MESSAGES: usize = 16;

/// WebSocket settings for `--max-queued-bytes` and `--max-queued-messages`.
/// The bound on everything queued (reliable messages included) stays at
/// least the default and is never below the droppable one.
#[cfg(feature = "websocket")]
pub(super) fn websocket_config(
    max_queued_bytes: usize,
    max_queued_messages: usize,
) -> Result<clasp_router::WebSocketConfig> {
    if max_queued_bytes < MIN_QUEUED_BYTES {
        anyhow::bail!("--max-queued-bytes must be at least {MIN_QUEUED_BYTES}");
    }
    if max_queued_messages < MIN_QUEUED_MESSAGES {
        anyhow::bail!("--max-queued-messages must be at least {MIN_QUEUED_MESSAGES}");
    }
    let defaults = clasp_router::WebSocketConfig::default();
    Ok(clasp_router::WebSocketConfig {
        max_queued_bytes,
        channel_buffer_size: max_queued_messages,
        max_reliable_bytes: defaults.max_reliable_bytes.max(max_queued_bytes),
        ..defaults
    })
}

/// The listeners `config` turns on, and their names for the banner. Fails
/// if none is on.
pub(super) fn multi_protocol_config(
    // Unused only in a build with no listener feature.
    #[allow(unused_variables)] config: &RelayConfig,
) -> Result<(MultiProtocolConfig, Vec<&'static str>)> {
    #[allow(unused_mut)]
    let mut protocols = Vec::new();

    // WebSocket (default)
    #[cfg(feature = "websocket")]
    let websocket_addr = if !config.no_websocket {
        let addr = format!("{}:{}", config.host, config.ws_port);
        let scheme = if config.ws_tls { "wss" } else { "ws" };
        tracing::info!("WebSocket: {}://{}", scheme, addr);
        protocols.push("WebSocket");
        Some(addr)
    } else {
        None
    };
    #[cfg(feature = "websocket")]
    let websocket_tls = match (config.ws_tls, config.no_websocket) {
        (true, true) => anyhow::bail!("--ws-tls with --no-websocket: nothing to serve over TLS"),
        (true, false) => {
            let (tls, files) = super::ws_tls::server_config(config)?;
            super::ws_tls::spawn_reload(files);
            Some(tls)
        }
        (false, _) => None,
    };

    #[cfg(feature = "websocket")]
    let websocket_config = Some(websocket_config(
        config.max_queued_bytes,
        config.max_queued_messages,
    )?);

    #[cfg(feature = "quic")]
    let quic_config = match config.quic_port {
        Some(quic_port) => {
            let addr: SocketAddr = format!("{}:{}", config.host, quic_port).parse()?;
            let quic = quic(config, addr)?;
            tracing::info!("QUIC: {}", addr);
            protocols.push("QUIC");
            Some(quic)
        }
        None => None,
    };

    #[cfg(feature = "mqtt-server")]
    let mqtt_config = if let Some(mqtt_port) = config.mqtt_port {
        let addr = format!("{}:{}", config.host, mqtt_port);
        let scheme = if config.mqtt_tls { "mqtts" } else { "mqtt" };
        tracing::info!(
            "MQTT: {}://{} (namespace: {})",
            scheme,
            addr,
            config.mqtt_namespace
        );
        protocols.push("MQTT");
        let anonymous_scopes = config.listen.anonymous_mqtt_scopes(&config.mqtt_namespace);
        if let (Some(scopes), Some(_)) = (&anonymous_scopes, config.auth_port) {
            tracing::warn!(
                "MQTT clients without a password are let in with {}",
                scopes.join(",")
            );
        }

        Some(clasp_router::MqttServerConfig {
            bind_addr: addr,
            namespace: config.mqtt_namespace.clone(),
            // The router turns this on when it is authenticated.
            require_auth: false,
            anonymous_scopes,
            tls: config
                .cert
                .as_ref()
                .zip(config.key.as_ref())
                .filter(|_| config.mqtt_tls)
                .map(|(cert, key)| clasp_router::adapters::TlsConfig {
                    cert_path: cert.to_string_lossy().into_owned(),
                    key_path: key.to_string_lossy().into_owned(),
                }),
            max_clients: config.max_sessions,
            session_timeout_secs: config.session_timeout,
        })
    } else {
        None
    };

    #[cfg(feature = "osc-server")]
    let osc_config = if let Some(osc_port) = config.osc_port {
        let addr = format!("{}:{}", config.host, osc_port);
        tracing::info!("OSC: udp://{} (namespace: {})", addr, config.osc_namespace);
        protocols.push("OSC");

        Some(clasp_router::OscServerConfig {
            bind_addr: addr,
            namespace: config.osc_namespace.clone(),
            session_timeout_secs: 30,
            auto_subscribe: false,
            ..Default::default()
        })
    } else {
        None
    };

    if protocols.is_empty() {
        anyhow::bail!("No protocols enabled. Enable at least one of: WebSocket, QUIC, MQTT, OSC");
    }

    // The rest default: a dependency such as clasp-console can turn on a
    // router feature (WebSocket) that this build of the relay leaves off.
    #[allow(clippy::needless_update)]
    let multi_config = MultiProtocolConfig {
        #[cfg(feature = "websocket")]
        websocket_addr,
        #[cfg(feature = "websocket")]
        websocket_tls,
        #[cfg(feature = "websocket")]
        websocket_config,
        #[cfg(feature = "quic")]
        quic: quic_config,
        #[cfg(feature = "mqtt-server")]
        mqtt: mqtt_config,
        #[cfg(feature = "osc-server")]
        osc: osc_config,
        ..Default::default()
    };
    Ok((multi_config, protocols))
}

/// The QUIC listener on `addr`, with the certificate and key from
/// `--cert` and `--key`.
#[cfg(feature = "quic")]
fn quic(config: &RelayConfig, addr: SocketAddr) -> Result<clasp_router::QuicServerConfig> {
    let cert_path = config
        .cert
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("--cert required for QUIC"))?;
    let key_path = config
        .key
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("--key required for QUIC"))?;

    let cert_pem = std::fs::read(cert_path)?;
    let key_pem = std::fs::read(key_path)?;

    // Parse PEM to DER
    let cert_der = rustls_pemfile::certs(&mut cert_pem.as_slice())
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("No certificate found in PEM file"))?
        .to_vec();

    let key_der = rustls_pemfile::private_key(&mut key_pem.as_slice())?
        .ok_or_else(|| anyhow::anyhow!("No private key found in PEM file"))?
        .secret_der()
        .to_vec();

    Ok(clasp_router::QuicServerConfig {
        addr,
        cert: cert_der,
        key: key_der,
    })
}

/// Log what this relay is: its listeners, limits, security, pod id, bus,
/// presence and TTLs.
pub(super) fn log_banner(config: &RelayConfig, router: &Router, protocols: &[&str]) {
    tracing::info!("Server name: {}", config.name);
    tracing::info!("Protocols: {}", protocols.join(", "));
    tracing::info!(
        "Max sessions: {}, Timeout: {}s",
        config.max_sessions,
        config.session_timeout
    );
    let security = if config.auth_port.is_some() {
        "Authenticated"
    } else {
        "Open"
    };
    tracing::info!("Security: {:?}", security);
    tracing::info!("Pod id: {}", router.pod_id());
    match config.nats_url {
        Some(ref url) => tracing::info!(
            "Signal bus: NATS at {} (auth: {}, cross-pod delivery enabled)",
            redact_url(url),
            super::cluster::nats_auth_label(config)
        ),
        None => tracing::info!("Signal bus: in-process (single node; use --nats-url to cluster)"),
    }
    match config.redis_url {
        Some(ref url) => tracing::info!(
            "Presence: Redis at {} (ttl {}s, heartbeat {}s, cross-pod direct messages enabled)",
            redact_url(url),
            config.presence_ttl,
            config.presence_heartbeat
        ),
        None if config.nats_url.is_some() => tracing::info!(
            "Presence: none (direct messages reach sessions on this pod only; use --redis-url)"
        ),
        None => {}
    }
    if config.no_ttl {
        tracing::info!("TTL: disabled (unlimited parameter lifetime)");
    } else {
        tracing::info!(
            "TTL: param={}s, signal={}s",
            config.param_ttl,
            config.signal_ttl
        );
    }
    tracing::info!("────────────────────────────────────────────────────────────────");
}

#[cfg(all(test, feature = "websocket"))]
#[path = "protocols_tests.rs"]
mod tests;
