//! Router and transport configuration.

use crate::state::RouterStateConfig;
use clasp_core::SecurityMode;
#[cfg(feature = "quic")]
use std::net::SocketAddr;

/// Transport configuration for multi-transport serving.
///
/// Use with `Router::serve_multi()` to run multiple transports simultaneously.
#[derive(Debug, Clone)]
pub enum TransportConfig {
    /// WebSocket transport (default, works everywhere)
    #[cfg(feature = "websocket")]
    WebSocket {
        /// Listen address, e.g., "0.0.0.0:7330"
        addr: String,
    },

    /// QUIC transport (high-performance, requires UDP)
    ///
    /// **WARNING**: Not supported on DigitalOcean App Platform or most PaaS.
    /// Use a VPS/Droplet for QUIC support.
    #[cfg(feature = "quic")]
    Quic {
        /// Listen address
        addr: SocketAddr,
        /// TLS certificate (DER format)
        cert: Vec<u8>,
        /// TLS private key (DER format)
        key: Vec<u8>,
    },
}

/// Multi-protocol server configuration.
///
/// Configure which protocols the router should accept connections on.
/// All configured protocols share the same router state.
///
/// # Example
///
/// ```no_run
/// use clasp_router::{Router, MultiProtocolConfig};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let router = Router::default();
/// let config = MultiProtocolConfig {
///     websocket_addr: Some("0.0.0.0:7330".into()),
///     #[cfg(feature = "mqtt-server")]
///     mqtt: None,
///     #[cfg(feature = "osc-server")]
///     osc: None,
///     ..Default::default()
/// };
/// router.serve_all(config).await?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default)]
pub struct MultiProtocolConfig {
    /// WebSocket listen address (e.g., "0.0.0.0:7330")
    #[cfg(feature = "websocket")]
    pub websocket_addr: Option<String>,

    /// Serve the WebSocket listener over TLS (`wss://`) with this rustls
    /// config (`clasp_transport::rustls`).
    #[cfg(feature = "websocket-tls")]
    pub websocket_tls: Option<std::sync::Arc<clasp_transport::rustls::ServerConfig>>,

    /// WebSocket settings (queue bounds, timeouts) for the WebSocket
    /// listener, plain or TLS. `None` keeps `WebSocketConfig::default()`.
    #[cfg(feature = "websocket")]
    pub websocket_config: Option<clasp_transport::WebSocketConfig>,

    /// QUIC configuration
    #[cfg(feature = "quic")]
    pub quic: Option<QuicServerConfig>,

    /// MQTT server configuration
    #[cfg(feature = "mqtt-server")]
    pub mqtt: Option<crate::adapters::MqttServerConfig>,

    /// OSC server configuration
    #[cfg(feature = "osc-server")]
    pub osc: Option<crate::adapters::OscServerConfig>,
}

/// QUIC server configuration
#[cfg(feature = "quic")]
#[derive(Debug, Clone)]
pub struct QuicServerConfig {
    /// Listen address
    pub addr: SocketAddr,
    /// TLS certificate (DER format)
    pub cert: Vec<u8>,
    /// TLS private key (DER format)
    pub key: Vec<u8>,
}

/// Router configuration
#[derive(Debug, Clone)]
pub struct RouterConfig {
    /// Server name
    pub name: String,
    /// Supported features
    pub features: Vec<String>,
    /// Maximum concurrent sessions (0 = unlimited). A connection past the
    /// limit is closed before its handshake.
    pub max_sessions: usize,
    /// Session idle timeout in seconds (0 disables it). A session with no
    /// traffic in either direction for this long is sent a CLASP PING and,
    /// where the transport has one, a transport keepalive (a WebSocket ping,
    /// which any WebSocket stack answers by itself). If nothing comes back by
    /// the next sweep, the session is torn down with ERROR 502 and its
    /// connection closed, so the client can reconnect.
    pub session_timeout: u64,
    /// Security mode (Open or Authenticated)
    pub security_mode: SecurityMode,
    /// Maximum subscriptions per session (0 = unlimited). A SUBSCRIBE past
    /// the limit is answered with ERROR 429.
    pub max_subscriptions_per_session: usize,
    /// Enable gesture move coalescing (reduces bandwidth for high-frequency touch input)
    pub gesture_coalescing: bool,
    /// Gesture move coalesce interval in milliseconds (default: 16ms = 60fps)
    pub gesture_coalesce_interval_ms: u64,
    /// Sustained operations per second per client (0 = unlimited). A
    /// BUNDLE counts each message it carries; MQTT and OSC clients are held
    /// to the same limit.
    pub max_messages_per_second: u32,
    /// Operations a client may send at once above the sustained rate
    /// (0 = twice the rate).
    pub rate_limit_burst: u32,
    /// Enable rate limiting
    pub rate_limiting_enabled: bool,
    /// State store configuration (TTL, limits)
    pub state_config: RouterStateConfig,
}

impl RouterConfig {
    /// The per-session rate limit this config asks for.
    pub fn rate_limit(&self) -> crate::RateLimit {
        if self.rate_limiting_enabled {
            crate::RateLimit::new(self.max_messages_per_second, self.rate_limit_burst)
        } else {
            crate::RateLimit::OFF
        }
    }
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            name: "Clasp Router".to_string(),
            features: vec![
                "param".to_string(),
                "event".to_string(),
                "stream".to_string(),
                "timeline".to_string(),
                "gesture".to_string(),
            ],
            max_sessions: 100,
            session_timeout: 300,
            security_mode: SecurityMode::Open,
            max_subscriptions_per_session: 1000, // 0 = unlimited
            gesture_coalescing: true,
            gesture_coalesce_interval_ms: 16,
            max_messages_per_second: 1000, // 1000 msgs/sec default
            rate_limit_burst: 0,
            rate_limiting_enabled: true,
            state_config: RouterStateConfig::default(), // 1 hour TTL by default
        }
    }
}

/// Builder for RouterConfig
#[derive(Debug, Clone, Default)]
pub struct RouterConfigBuilder {
    config: RouterConfig,
}

impl RouterConfigBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.config.name = name.into();
        self
    }

    pub fn max_sessions(mut self, max: usize) -> Self {
        self.config.max_sessions = max;
        self
    }

    pub fn session_timeout(mut self, secs: u64) -> Self {
        self.config.session_timeout = secs;
        self
    }

    pub fn security_mode(mut self, mode: SecurityMode) -> Self {
        self.config.security_mode = mode;
        self
    }

    pub fn gesture_coalescing(mut self, enabled: bool) -> Self {
        self.config.gesture_coalescing = enabled;
        self
    }

    pub fn gesture_coalesce_interval_ms(mut self, ms: u64) -> Self {
        self.config.gesture_coalesce_interval_ms = ms;
        self
    }

    /// Maximum subscriptions per session (0 = unlimited).
    pub fn max_subscriptions_per_session(mut self, max: usize) -> Self {
        self.config.max_subscriptions_per_session = max;
        self
    }

    /// Per-session message rate limit, enforced when rate limiting is on.
    pub fn max_messages_per_second(mut self, max: u32) -> Self {
        self.config.max_messages_per_second = max;
        self
    }

    /// Turn per-session rate limiting on or off.
    pub fn rate_limiting_enabled(mut self, enabled: bool) -> Self {
        self.config.rate_limiting_enabled = enabled;
        self
    }

    /// Operations a client may send at once above the sustained rate
    /// (0 = twice the rate).
    pub fn rate_limit_burst(mut self, burst: u32) -> Self {
        self.config.rate_limit_burst = burst;
        self
    }

    pub fn build(self) -> RouterConfig {
        self.config
    }
}
