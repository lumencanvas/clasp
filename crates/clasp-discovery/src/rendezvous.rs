//! Rendezvous Server for WAN Discovery
//!
//! A simple HTTP REST API that enables CLASP devices to discover each other
//! across the internet when mDNS/broadcast discovery is not available.
//!
//! ## Protocol
//!
//! Per the CLASP Protocol specification (§3.1.3), the rendezvous server provides:
//!
//! - `POST /api/v1/register` - Register a device with its endpoints
//! - `GET /api/v1/discover` - Discover registered devices (optionally filtered by tag)
//! - `DELETE /api/v1/unregister/{id}` - Unregister a device
//! - `POST /api/v1/refresh/{id}` - Extend a registration
//!
//! Only the registrant can unregister or refresh a device: registering
//! returns a `secret`, sent back as `Authorization: Bearer <secret>`.
//! With a token validator ([`RendezvousServer::with_validator`]),
//! registering and discovering need a valid token in the same header.
//! Registrations are capped in size, per source address and in total; a
//! full server refuses new ones rather than dropping old ones.
//!
//! ## Usage
//!
//! ```no_run
//! use clasp_discovery::rendezvous::{RendezvousServer, RendezvousConfig};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let server = RendezvousServer::new(RendezvousConfig::default());
//! server.serve("0.0.0.0:7340").await?;
//! # Ok(())
//! # }
//! ```
//!
//! ## Client Usage
//!
//! ```no_run
//! use clasp_discovery::rendezvous::{RendezvousClient, DeviceRegistration};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let client = RendezvousClient::new("https://relay.clasp.to");
//!
//! // Register this device
//! client.register(DeviceRegistration {
//!     name: "My Device".to_string(),
//!     public_key: None,
//!     features: vec!["param".to_string(), "event".to_string()],
//!     endpoints: [("ws".to_string(), "wss://my-device.local:7330".to_string())].into(),
//!     tags: vec!["studio".to_string()],
//!     ..Default::default()
//! }).await?;
//!
//! // Discover other devices
//! let devices = client.discover(Some("studio")).await?;
//! # Ok(())
//! # }
//! ```

use axum::{
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
    Extension, Json, Router,
};
use clasp_core::security::{TokenValidator, ValidationResult};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing::{debug, info};

use crate::error::Result;

mod guard;
mod serve;
pub use guard::Source;

/// Default rendezvous port
pub const DEFAULT_RENDEZVOUS_PORT: u16 = 7340;

/// Device registration request
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRegistration {
    /// Human-readable device name
    pub name: String,
    /// Optional public key for secure identification (base64 encoded)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// Supported features (param, event, stream, gesture, timeline)
    #[serde(default)]
    pub features: Vec<String>,
    /// Available endpoints (transport -> URL mapping)
    pub endpoints: HashMap<String, String>,
    /// Tags for filtering (e.g., "studio", "live", "dev")
    #[serde(default)]
    pub tags: Vec<String>,
    /// Device metadata
    #[serde(default)]
    pub metadata: HashMap<String, String>,
}

impl Default for DeviceRegistration {
    fn default() -> Self {
        Self {
            name: "CLASP Device".to_string(),
            public_key: None,
            features: vec!["param".to_string(), "event".to_string()],
            endpoints: HashMap::new(),
            tags: Vec::new(),
            metadata: HashMap::new(),
        }
    }
}

/// Registration response
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationResponse {
    /// Assigned device ID, public: discovery shows it
    pub id: String,
    /// Proof of registration: send it as `Authorization: Bearer <secret>`
    /// to unregister or refresh the device. Only the registrant has it.
    #[serde(default)]
    pub secret: String,
    /// Server timestamp
    pub timestamp: u64,
    /// TTL in seconds (device should re-register before expiry)
    pub ttl: u64,
}

/// Registered device (includes server-side metadata)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredDevice {
    /// Device ID
    pub id: String,
    /// Device name
    pub name: String,
    /// Public key (if provided)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// Supported features
    pub features: Vec<String>,
    /// Available endpoints
    pub endpoints: HashMap<String, String>,
    /// Tags
    pub tags: Vec<String>,
    /// Device metadata
    #[serde(default)]
    pub metadata: HashMap<String, String>,
    /// Registration timestamp
    pub registered_at: u64,
    /// Last seen timestamp
    pub last_seen: u64,
}

/// Discovery query parameters
#[derive(Debug, Clone, Deserialize)]
pub struct DiscoverQuery {
    /// Filter by tag
    pub tag: Option<String>,
    /// Filter by feature
    pub feature: Option<String>,
    /// Maximum results
    pub limit: Option<usize>,
}

/// Internal device state
#[derive(Debug, Clone)]
struct DeviceState {
    registration: DeviceRegistration,
    id: String,
    secret: String,
    source: Source,
    registered_at: Instant,
    last_seen: Instant,
}

impl DeviceState {
    fn to_registered_device(&self) -> RegisteredDevice {
        let now = clasp_core::time::now();
        let age = self.registered_at.elapsed().as_micros() as u64;
        let last_seen_age = self.last_seen.elapsed().as_micros() as u64;

        RegisteredDevice {
            id: self.id.clone(),
            name: self.registration.name.clone(),
            public_key: self.registration.public_key.clone(),
            features: self.registration.features.clone(),
            endpoints: self.registration.endpoints.clone(),
            tags: self.registration.tags.clone(),
            metadata: self.registration.metadata.clone(),
            registered_at: now.saturating_sub(age),
            last_seen: now.saturating_sub(last_seen_age),
        }
    }
}

/// Rendezvous server configuration
#[derive(Debug, Clone)]
pub struct RendezvousConfig {
    /// Time-to-live for registrations (seconds)
    pub ttl: u64,
    /// Maximum devices registered from one source address (an IPv6 /64);
    /// 0 = unlimited. Past it, registering gets 429.
    pub max_devices_per_source: usize,
    /// Maximum total devices. A full server answers registering with 503.
    pub max_total_devices: usize,
    /// Cleanup interval (seconds)
    pub cleanup_interval: u64,
    /// Largest registration body accepted, in bytes (413 past it).
    pub max_body_bytes: usize,
    /// How long [`RendezvousServer::serve`] gives a client, from
    /// connecting, to send a request's headers.
    pub header_read_timeout: Duration,
    /// How long a request gets to be answered (408 after that).
    pub request_timeout: Duration,
}

impl Default for RendezvousConfig {
    fn default() -> Self {
        Self {
            ttl: 300,                   // 5 minutes
            max_devices_per_source: 10, // 10 devices per IP
            max_total_devices: 10000,   // 10k total devices
            cleanup_interval: 60,       // Clean up every minute
            max_body_bytes: 4096,
            header_read_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
        }
    }
}

/// Shared server state
type Refusal = (StatusCode, String);

struct ServerState {
    config: RendezvousConfig,
    devices: DashMap<String, DeviceState>,
    /// Live registrations per source.
    per_source: DashMap<Source, usize>,
    validator: Option<Arc<dyn TokenValidator>>,
}

impl ServerState {
    fn new(config: RendezvousConfig) -> Self {
        Self {
            config,
            devices: DashMap::new(),
            per_source: DashMap::new(),
            validator: None,
        }
    }

    /// With a validator, the request must carry a valid token.
    fn authorize(&self, headers: &HeaderMap) -> std::result::Result<(), Refusal> {
        let Some(validator) = &self.validator else {
            return Ok(());
        };
        match guard::bearer(headers).map(|token| validator.validate(token)) {
            Some(ValidationResult::Valid(_)) => Ok(()),
            _ => Err((StatusCode::UNAUTHORIZED, "a valid token is required".into())),
        }
    }

    fn register(
        &self,
        registration: DeviceRegistration,
        source: Source,
    ) -> std::result::Result<RegistrationResponse, Refusal> {
        if self.devices.len() >= self.config.max_total_devices {
            return Err((StatusCode::SERVICE_UNAVAILABLE, "registry full".into()));
        }
        {
            let mut count = self.per_source.entry(source).or_insert(0);
            let max = self.config.max_devices_per_source;
            if max > 0 && *count >= max {
                return Err((
                    StatusCode::TOO_MANY_REQUESTS,
                    format!("at most {max} devices per source"),
                ));
            }
            *count += 1;
        }

        let id = uuid::Uuid::new_v4().to_string();
        let secret = guard::new_secret();
        let now = Instant::now();

        let state = DeviceState {
            registration,
            id: id.clone(),
            secret: secret.clone(),
            source,
            registered_at: now,
            last_seen: now,
        };

        self.devices.insert(id.clone(), state);

        Ok(RegistrationResponse {
            id,
            secret,
            timestamp: clasp_core::time::now(),
            ttl: self.config.ttl,
        })
    }

    /// A registration from `source` is gone.
    fn release(&self, source: Source) {
        if let Some(mut count) = self.per_source.get_mut(&source) {
            *count = count.saturating_sub(1);
        }
        self.per_source.remove_if(&source, |_, count| *count == 0);
    }

    /// Remove the device if `secret` is its registration secret.
    fn unregister(&self, id: &str, secret: &str) -> bool {
        match self
            .devices
            .remove_if(id, |_, device| guard::same_secret(&device.secret, secret))
        {
            Some((_, device)) => {
                self.release(device.source);
                true
            }
            None => false,
        }
    }

    fn discover(&self, query: &DiscoverQuery) -> Vec<RegisteredDevice> {
        let limit = query.limit.unwrap_or(100).min(1000);

        self.devices
            .iter()
            .filter(|entry| {
                // Filter by tag
                if let Some(ref tag) = query.tag {
                    if !entry.registration.tags.contains(tag) {
                        return false;
                    }
                }
                // Filter by feature
                if let Some(ref feature) = query.feature {
                    if !entry.registration.features.contains(feature) {
                        return false;
                    }
                }
                true
            })
            .take(limit)
            .map(|entry| entry.to_registered_device())
            .collect()
    }

    fn cleanup_expired(&self) {
        let ttl = Duration::from_secs(self.config.ttl);
        let now = Instant::now();

        let mut expired = Vec::new();
        self.devices.retain(|_, state| {
            let live = now.duration_since(state.last_seen) < ttl;
            if !live {
                expired.push(state.source);
            }
            live
        });
        for source in expired {
            self.release(source);
        }
    }

    /// Extend the registration if `secret` is its registration secret.
    fn refresh(&self, id: &str, secret: &str) -> bool {
        match self.devices.get_mut(id) {
            Some(mut entry) if guard::same_secret(&entry.secret, secret) => {
                entry.last_seen = Instant::now();
                true
            }
            _ => false,
        }
    }
}

/// Rendezvous HTTP server
pub struct RendezvousServer {
    config: RendezvousConfig,
    validator: Option<Arc<dyn TokenValidator>>,
}

impl RendezvousServer {
    pub fn new(config: RendezvousConfig) -> Self {
        Self {
            config,
            validator: None,
        }
    }

    /// Require a token this validator accepts to register or discover.
    pub fn with_validator(mut self, validator: Arc<dyn TokenValidator>) -> Self {
        self.validator = Some(validator);
        self
    }

    /// Create the Axum router. A server that wants per-source limits puts
    /// the peer address on each request, as `ConnectInfo<SocketAddr>` or a
    /// bare `SocketAddr` extension; without one, all requests share one
    /// source.
    pub fn router(&self) -> Router {
        let mut state = ServerState::new(self.config.clone());
        state.validator = self.validator.clone();
        let state = Arc::new(state);

        // Start cleanup task
        let cleanup_state = Arc::clone(&state);
        let cleanup_interval = self.config.cleanup_interval;
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(cleanup_interval));
            loop {
                interval.tick().await;
                cleanup_state.cleanup_expired();
                debug!(
                    "Cleanup: {} devices registered",
                    cleanup_state.devices.len()
                );
            }
        });

        Router::new()
            .route("/api/v1/register", post(handle_register))
            .route("/api/v1/discover", get(handle_discover))
            .route("/api/v1/unregister/:id", delete(handle_unregister))
            .route("/api/v1/refresh/:id", post(handle_refresh))
            .route("/api/v1/health", get(handle_health))
            .layer(
                CorsLayer::new()
                    .allow_origin(Any)
                    .allow_methods(Any)
                    .allow_headers(Any),
            )
            .layer(DefaultBodyLimit::max(self.config.max_body_bytes))
            .layer(TraceLayer::new_for_http())
            .with_state(state)
    }

    /// Serve on `addr` until the listener fails, with the config's header
    /// and request timeouts and one request per connection.
    pub async fn serve(&self, addr: &str) -> Result<()> {
        let addr: SocketAddr = addr
            .parse()
            .map_err(|e| crate::error::DiscoveryError::Other(format!("Invalid address: {}", e)))?;

        info!("Rendezvous server listening on {}", addr);

        let router = self.router();
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(crate::error::DiscoveryError::Io)?;

        match serve::run(
            listener,
            router,
            self.config.header_read_timeout,
            self.config.request_timeout,
        )
        .await {}
    }
}

impl Default for RendezvousServer {
    fn default() -> Self {
        Self::new(RendezvousConfig::default())
    }
}

// === HTTP Handlers ===

async fn handle_register(
    State(state): State<Arc<ServerState>>,
    connect: Option<ConnectInfo<SocketAddr>>,
    peer: Option<Extension<SocketAddr>>,
    headers: HeaderMap,
    Json(registration): Json<DeviceRegistration>,
) -> std::result::Result<(StatusCode, Json<RegistrationResponse>), Refusal> {
    state.authorize(&headers)?;
    debug!("Registering device: {}", registration.name);
    let source = Source::of(connect.map(|c| c.0).or(peer.map(|p| p.0)));
    let response = state.register(registration, source)?;
    Ok((StatusCode::CREATED, Json(response)))
}

async fn handle_discover(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<DiscoverQuery>,
) -> std::result::Result<Json<Vec<RegisteredDevice>>, Refusal> {
    state.authorize(&headers)?;
    debug!(
        "Discovery query: tag={:?}, feature={:?}",
        query.tag, query.feature
    );
    Ok(Json(state.discover(&query)))
}

/// Without the device's secret this is 404, as for a device that does not
/// exist, so it does not say which ids are live.
async fn handle_unregister(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> StatusCode {
    if state.unregister(&id, guard::bearer(&headers).unwrap_or_default()) {
        debug!("Unregistered device: {}", id);
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn handle_refresh(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> StatusCode {
    if state.refresh(&id, guard::bearer(&headers).unwrap_or_default()) {
        debug!("Refreshed device: {}", id);
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn handle_health() -> &'static str {
    "OK"
}

// === Client ===

/// Rendezvous client for device registration and discovery.
///
/// It keeps the secret of each device it registers, so it can unregister
/// and refresh them; another client cannot.
pub struct RendezvousClient {
    base_url: String,
    client: reqwest::Client,
    token: Option<String>,
    secrets: parking_lot::Mutex<HashMap<String, String>>,
}

impl RendezvousClient {
    /// Create a new rendezvous client
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            client: reqwest::Client::new(),
            token: None,
            secrets: parking_lot::Mutex::new(HashMap::new()),
        }
    }

    /// Send this token to register and discover, for a server that
    /// requires one.
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    fn authorized(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    /// Register this device with the rendezvous server. A refusal (no
    /// valid token, too many devices, too large) is an error.
    pub async fn register(
        &self,
        registration: DeviceRegistration,
    ) -> std::result::Result<RegistrationResponse, reqwest::Error> {
        let url = format!("{}/api/v1/register", self.base_url);
        let response: RegistrationResponse = self
            .authorized(self.client.post(&url))
            .json(&registration)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.secrets
            .lock()
            .insert(response.id.clone(), response.secret.clone());
        Ok(response)
    }

    /// Discover devices from the rendezvous server
    pub async fn discover(
        &self,
        tag: Option<&str>,
    ) -> std::result::Result<Vec<RegisteredDevice>, reqwest::Error> {
        let url = format!("{}/api/v1/discover", self.base_url);
        let mut request = self.authorized(self.client.get(&url));
        if let Some(tag) = tag {
            request = request.query(&[("tag", tag)]);
        }
        request.send().await?.error_for_status()?.json().await
    }

    /// The request for a device this client registered, with its secret.
    fn with_secret(&self, request: reqwest::RequestBuilder, id: &str) -> reqwest::RequestBuilder {
        match self.secrets.lock().get(id) {
            Some(secret) => request.bearer_auth(secret),
            None => request,
        }
    }

    /// Unregister a device this client registered. `false` for any other.
    pub async fn unregister(&self, id: &str) -> std::result::Result<bool, reqwest::Error> {
        let url = format!("{}/api/v1/unregister/{}", self.base_url, id);
        let response = self
            .with_secret(self.client.delete(&url), id)
            .send()
            .await?;
        let removed = response.status().is_success();
        if removed {
            self.secrets.lock().remove(id);
        }
        Ok(removed)
    }

    /// Refresh a registration this client made (extend its TTL).
    pub async fn refresh(&self, id: &str) -> std::result::Result<bool, reqwest::Error> {
        let url = format!("{}/api/v1/refresh/{}", self.base_url, id);
        let response = self.with_secret(self.client.post(&url), id).send().await?;
        Ok(response.status().is_success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl ServerState {
        fn register_from(
            &self,
            registration: DeviceRegistration,
        ) -> std::result::Result<RegistrationResponse, Refusal> {
            self.register(registration, Source::default())
        }
    }

    #[test]
    fn sources_are_capped_and_released() {
        let state = ServerState::new(RendezvousConfig {
            max_devices_per_source: 2,
            max_total_devices: 3,
            ..Default::default()
        });
        let a = Source::of(Some("10.0.0.1:1".parse().unwrap()));
        let b = Source::of(Some("10.0.0.2:1".parse().unwrap()));
        let first = state.register(DeviceRegistration::default(), a).unwrap();
        state.register(DeviceRegistration::default(), a).unwrap();
        let refused = state.register(DeviceRegistration::default(), a);
        assert_eq!(refused.unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);
        state.register(DeviceRegistration::default(), b).unwrap();
        // Full: refused, nothing evicted.
        let full = state.register(DeviceRegistration::default(), b);
        assert_eq!(full.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(state.devices.len(), 3);
        // Unregistering frees the source's slot.
        assert!(state.unregister(&first.id, &first.secret));
        state.register(DeviceRegistration::default(), a).unwrap();
    }

    #[test]
    fn expiry_releases_the_source() {
        let state = ServerState::new(RendezvousConfig {
            ttl: 0,
            max_devices_per_source: 1,
            ..Default::default()
        });
        state.register_from(DeviceRegistration::default()).unwrap();
        state.cleanup_expired();
        assert!(state.per_source.is_empty());
        state.register_from(DeviceRegistration::default()).unwrap();
    }

    #[test]
    fn test_device_registration_default() {
        let reg = DeviceRegistration::default();
        assert_eq!(reg.name, "CLASP Device");
        assert!(reg.endpoints.is_empty());
    }

    #[test]
    fn test_server_state_register() {
        let state = ServerState::new(RendezvousConfig::default());
        let registration = DeviceRegistration {
            name: "Test Device".to_string(),
            endpoints: [("ws".to_string(), "ws://localhost:7330".to_string())].into(),
            ..Default::default()
        };

        let response = state.register(registration, Source::default()).unwrap();
        assert!(!response.id.is_empty());
        assert!(response.ttl > 0);
    }

    #[test]
    fn test_server_state_discover() {
        let state = ServerState::new(RendezvousConfig::default());

        // Register two devices with different tags
        state
            .register_from(DeviceRegistration {
                name: "Studio Device".to_string(),
                tags: vec!["studio".to_string()],
                endpoints: [("ws".to_string(), "ws://studio:7330".to_string())].into(),
                ..Default::default()
            })
            .unwrap();

        state
            .register_from(DeviceRegistration {
                name: "Live Device".to_string(),
                tags: vec!["live".to_string()],
                endpoints: [("ws".to_string(), "ws://live:7330".to_string())].into(),
                ..Default::default()
            })
            .unwrap();

        // Discover all
        let all = state.discover(&DiscoverQuery {
            tag: None,
            feature: None,
            limit: None,
        });
        assert_eq!(all.len(), 2);

        // Discover by tag
        let studio = state.discover(&DiscoverQuery {
            tag: Some("studio".to_string()),
            feature: None,
            limit: None,
        });
        assert_eq!(studio.len(), 1);
        assert_eq!(studio[0].name, "Studio Device");
    }

    #[test]
    fn test_server_state_unregister() {
        let state = ServerState::new(RendezvousConfig::default());
        let response = state
            .register(DeviceRegistration::default(), Source::default())
            .unwrap();

        assert!(!state.unregister(&response.id, "not the secret"));
        assert!(state.unregister(&response.id, &response.secret));
        assert!(!state.unregister(&response.id, &response.secret)); // Already removed
    }

    #[test]
    fn test_server_state_refresh() {
        let state = ServerState::new(RendezvousConfig::default());
        let response = state
            .register(DeviceRegistration::default(), Source::default())
            .unwrap();

        assert!(state.refresh(&response.id, &response.secret));
        assert!(!state.refresh(&response.id, ""));
        assert!(!state.refresh("nonexistent", &response.secret));
    }
}
