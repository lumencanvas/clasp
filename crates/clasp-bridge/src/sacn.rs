//! sACN/E1.31 (Streaming ACN) bridge
//!
//! Implements the ANSI E1.31 protocol for streaming DMX512-A data over IP networks.
//! This is the standard for professional lighting installations, supporting:
//! - Multicast discovery and data transmission
//! - Priority-based source selection
//! - Synchronization between universes
//!
//! # Example
//!
//! ```no_run
//! use clasp_bridge::sacn::{SacnBridge, SacnBridgeConfig, SacnMode};
//! use clasp_bridge::Bridge;
//!
//! #[tokio::main]
//! async fn main() {
//!     let config = SacnBridgeConfig {
//!         mode: SacnMode::Receiver,
//!         universes: vec![1, 2, 3],
//!         priority: 100,
//!         ..Default::default()
//!     };
//!
//!     let mut bridge = SacnBridge::new(config);
//!     let mut events = bridge.start().await.unwrap();
//!
//!     while let Some(event) = events.recv().await {
//!         println!("sACN event: {:?}", event);
//!     }
//! }
//! ```

use async_trait::async_trait;
use clasp_core::{Message, SetMessage, Value};
use parking_lot::Mutex;
use sacn_lib::packet::ACN_SDT_MULTICAST_PORT;
use sacn_lib::receive::SacnReceiver;
use sacn_lib::source::SacnSource;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tracing::{debug, error, info, warn};

use crate::{Bridge, BridgeConfig as TraitBridgeConfig, BridgeError, BridgeEvent, Result};

/// sACN operating mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SacnMode {
    /// Send DMX data to the network
    Sender,
    /// Receive DMX data from the network
    #[default]
    Receiver,
    /// Both send and receive (bidirectional)
    Bidirectional,
}

/// sACN bridge configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SacnBridgeConfig {
    /// Operating mode
    #[serde(default)]
    pub mode: SacnMode,
    /// Universes to send/receive
    #[serde(default = "default_universes")]
    pub universes: Vec<u16>,
    /// Source name (for sender mode)
    #[serde(default = "default_source_name")]
    pub source_name: String,
    /// Priority (0-200, higher = more important)
    #[serde(default = "default_priority")]
    pub priority: u8,
    /// Network interface to bind to (None = all interfaces)
    #[serde(default)]
    pub bind_address: Option<String>,
    /// Use multicast (true) or unicast (false)
    #[serde(default = "default_multicast")]
    pub multicast: bool,
    /// Unicast destination addresses (only used if multicast = false), as
    /// `ip` or `ip:port`; without a port, the sACN port 5568
    #[serde(default)]
    pub unicast_destinations: Vec<String>,
    /// CLASP address namespace prefix
    #[serde(default = "default_namespace")]
    pub namespace: String,
    /// Preview data only (won't affect output)
    #[serde(default)]
    pub preview: bool,
    /// Synchronization address (0 = no sync)
    #[serde(default)]
    pub sync_address: u16,
}

fn default_universes() -> Vec<u16> {
    vec![1]
}

fn default_source_name() -> String {
    "CLASP sACN Bridge".to_string()
}

fn default_priority() -> u8 {
    100 // Middle priority
}

fn default_multicast() -> bool {
    true
}

fn default_namespace() -> String {
    "/sacn".to_string()
}

impl Default for SacnBridgeConfig {
    fn default() -> Self {
        Self {
            mode: SacnMode::Receiver,
            universes: default_universes(),
            source_name: default_source_name(),
            priority: default_priority(),
            bind_address: None,
            multicast: true,
            unicast_destinations: vec![],
            namespace: default_namespace(),
            preview: false,
            sync_address: 0,
        }
    }
}

/// How often an unchanged universe is sent again. Receivers drop a source
/// they have not heard from for 2.5 s (E1.31 network data loss); E1.31 asks
/// for a packet every 800 to 1000 ms while the data does not change.
pub const KEEP_ALIVE: Duration = Duration::from_millis(900);

/// The 513 bytes an E1.31 data packet carries for a universe: the null
/// (DMX level) start code, then the 512 slots.
pub fn with_start_code(slots: &[u8; 512]) -> [u8; 513] {
    let mut data = [0u8; 513];
    data[1..].copy_from_slice(slots);
    data
}

/// The 512 slots of received E1.31 data, which starts with the start code.
/// None for data with another start code (it carries something other than
/// levels, such as per-channel priorities) or no data. Missing trailing
/// slots are 0.
pub fn dmx_slots(data: &[u8]) -> Option<[u8; 512]> {
    let (&start_code, values) = data.split_first()?;
    if start_code != 0 {
        return None;
    }
    let mut slots = [0u8; 512];
    let n = values.len().min(512);
    slots[..n].copy_from_slice(&values[..n]);
    Some(slots)
}

/// The level (0 to 255) a value sets on an sACN channel, as since 4.5.0:
/// an `Int` is a level (clamped to 0..=255) and a `Float` is a fraction of
/// full, times 255, clamped and truncated, so `0.5` is 127 and `1.0` and
/// above are 255. JavaScript sends every number as a float, so a JavaScript
/// app sends fractions. NaN and values that are not numbers set nothing.
///
/// DMX and Art-Net read every number as a level instead (see
/// [`crate::mapping::dmx_level`]).
pub fn sacn_level(value: &Value) -> Option<u8> {
    match value {
        Value::Int(i) => Some((*i).clamp(0, 255) as u8),
        Value::Float(f) if f.is_nan() => None,
        Value::Float(f) => Some((f * 255.0).clamp(0.0, 255.0) as u8),
        _ => None,
    }
}

/// Parse `ip` or `ip:port`, using the sACN port 5568 when none is given.
pub fn parse_sacn_addr(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    text.parse::<SocketAddr>().ok().or_else(|| {
        text.trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .ok()
            .map(|ip| SocketAddr::new(ip, ACN_SDT_MULTICAST_PORT))
    })
}

/// When a sender sends each universe: as soon as it changes, and again
/// every [`KEEP_ALIVE`] while it does not. A universe nothing has been set
/// on yet is not sent, so starting a sender does not black out a universe
/// another console drives.
#[derive(Debug, Default)]
struct SendSchedule {
    last_sent: HashMap<u16, Instant>,
}

impl SendSchedule {
    fn due(&self, universe: u16, changed: bool, now: Instant) -> bool {
        changed
            || self
                .last_sent
                .get(&universe)
                .is_some_and(|sent| now.duration_since(*sent) >= KEEP_ALIVE)
    }

    fn sent(&mut self, universe: u16, now: Instant) {
        self.last_sent.insert(universe, now);
    }
}

/// sACN/E1.31 bridge
pub struct SacnBridge {
    config: TraitBridgeConfig,
    sacn_config: SacnBridgeConfig,
    running: Arc<Mutex<bool>>,
    /// Set to true to stop every task the bridge started (the receiver and
    /// the sender both watch it).
    shutdown_tx: Option<watch::Sender<bool>>,
    /// DMX data cache for sender mode (universe -> channel data)
    dmx_data: Arc<Mutex<HashMap<u16, [u8; 512]>>>,
    /// Channel for sending DMX data updates
    send_tx: Option<mpsc::Sender<(u16, u16, u8)>>, // (universe, channel, value)
}

impl SacnBridge {
    /// Create a new sACN bridge
    pub fn new(config: SacnBridgeConfig) -> Self {
        let bridge_config = TraitBridgeConfig {
            name: config.source_name.clone(),
            protocol: "sacn".to_string(),
            bidirectional: config.mode == SacnMode::Bidirectional,
            options: HashMap::new(),
        };

        // Initialize DMX data cache
        let mut dmx_data = HashMap::new();
        for &universe in &config.universes {
            dmx_data.insert(universe, [0u8; 512]);
        }

        Self {
            config: bridge_config,
            sacn_config: config,
            running: Arc::new(Mutex::new(false)),
            shutdown_tx: None,
            dmx_data: Arc::new(Mutex::new(dmx_data)),
            send_tx: None,
        }
    }

    /// Convert sACN data to CLASP message
    fn to_clasp_message(namespace: &str, universe: u16, channel: u16, value: u8) -> Message {
        Message::Set(SetMessage {
            address: format!("{}/{}/{}", namespace, universe, channel),
            value: Value::Int(value as i64),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    }

    /// Convert CLASP address to sACN universe/channel. The namespace must end
    /// at a '/', so /sacn1/5 is not /sacn/1/5.
    fn parse_address(namespace: &str, address: &str) -> Option<(u16, u16)> {
        let stripped = address
            .strip_prefix(namespace.trim_end_matches('/'))?
            .strip_prefix('/')?;
        let parts: Vec<&str> = stripped.split('/').collect();
        if parts.len() == 2 {
            let universe: u16 = parts[0].parse().ok()?;
            let channel: u16 = parts[1].parse().ok()?;
            if (1..=512).contains(&channel) {
                Some((universe, channel))
            } else {
                None
            }
        } else {
            None
        }
    }

    /// Run receiver mode
    async fn run_receiver(
        config: SacnBridgeConfig,
        bind_addr: SocketAddr,
        event_tx: mpsc::Sender<BridgeEvent>,
        mut stop: watch::Receiver<bool>,
        running: Arc<Mutex<bool>>,
    ) {
        // Create receiver
        let mut receiver = match SacnReceiver::with_ip(bind_addr, None) {
            Ok(r) => r,
            Err(e) => {
                error!("Failed to create sACN receiver: {}", e);
                let _ = event_tx
                    .send(BridgeEvent::Error(format!("sACN receiver error: {}", e)))
                    .await;
                return;
            }
        };

        // Subscribe to universes
        for &universe in &config.universes {
            if let Err(e) = receiver.listen_universes(&[universe]) {
                warn!("Failed to subscribe to universe {}: {}", universe, e);
            } else {
                info!("sACN subscribed to universe {}", universe);
            }
        }

        *running.lock() = true;
        let _ = event_tx.send(BridgeEvent::Connected).await;
        info!(
            "sACN receiver started on {:?}, universes: {:?}",
            bind_addr, config.universes
        );

        // Track previous values to only send changes
        let mut prev_values: HashMap<(u16, u16), u8> = HashMap::new();

        loop {
            tokio::select! {
                // Stopped, or the bridge is gone
                _ = stop.changed() => {
                    info!("sACN receiver shutting down");
                    break;
                }
                // Poll for data (non-blocking with timeout)
                _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => {
                    // Try to receive data
                    match receiver.recv(Some(std::time::Duration::from_millis(1))) {
                        Ok(packets) => {
                            for packet in packets {
                                let universe = packet.universe;
                                // The data starts with the start code; only
                                // null start code data carries levels.
                                let Some(data) = dmx_slots(&packet.values) else {
                                    continue;
                                };

                                // Send changes to CLASP
                                for (idx, &value) in data.iter().enumerate() {
                                    let channel = (idx + 1) as u16;
                                    let key = (universe, channel);

                                    // Only send if value changed
                                    if prev_values.get(&key) != Some(&value) {
                                        prev_values.insert(key, value);

                                        let msg = Self::to_clasp_message(
                                            &config.namespace,
                                            universe,
                                            channel,
                                            value,
                                        );

                                        if let Err(e) = event_tx.send(BridgeEvent::ToClasp(Box::new(msg))).await {
                                            debug!("Failed to send sACN data to CLASP: {}", e);
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            // Timeout is expected, other errors should be logged
                            if !e.to_string().contains("timeout") && !e.to_string().contains("WouldBlock") {
                                debug!("sACN receive error: {}", e);
                            }
                        }
                    }
                }
            }
        }

        *running.lock() = false;
        let _ = event_tx
            .send(BridgeEvent::Disconnected {
                reason: Some("Receiver stopped".to_string()),
            })
            .await;
    }

    /// Run sender mode. `destinations` are the unicast destinations, used
    /// when multicast is off.
    async fn run_sender(
        config: SacnBridgeConfig,
        destinations: Vec<SocketAddr>,
        dmx_data: Arc<Mutex<HashMap<u16, [u8; 512]>>>,
        event_tx: mpsc::Sender<BridgeEvent>,
        mut data_rx: mpsc::Receiver<(u16, u16, u8)>,
        mut stop: watch::Receiver<bool>,
        running: Arc<Mutex<bool>>,
    ) {
        // Send from a port of the system's choosing: a source does not need
        // 5568, and holding it would take unicast packets meant for a
        // receiver on this machine (a bidirectional bridge's own receiver).
        let any_port = SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0);
        let mut source = match SacnSource::with_ip(&config.source_name, any_port) {
            Ok(s) => s,
            Err(e) => {
                error!("Failed to create sACN source: {}", e);
                let _ = event_tx
                    .send(BridgeEvent::Error(format!("sACN source error: {}", e)))
                    .await;
                return;
            }
        };

        // Register universes
        for &universe in &config.universes {
            if let Err(e) = source.register_universe(universe) {
                warn!("Failed to register universe {}: {}", universe, e);
            }
        }

        *running.lock() = true;
        let _ = event_tx.send(BridgeEvent::Connected).await;
        info!(
            "sACN sender started, source: {}, universes: {:?}",
            config.source_name, config.universes
        );

        // Transmission interval (44Hz is typical for DMX)
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(23));
        let mut dirty_universes: HashSet<u16> = HashSet::new();
        let mut schedule = SendSchedule::default();

        loop {
            tokio::select! {
                // Stopped, or the bridge is gone
                _ = stop.changed() => {
                    info!("sACN sender shutting down");
                    // Send termination packets
                    for &universe in &config.universes {
                        let _ = source.terminate_stream(universe, 0);
                    }
                    break;
                }
                // Receive DMX data updates from CLASP
                Some((universe, channel, value)) = data_rx.recv() => {
                    if (1..=512).contains(&channel) {
                        let mut data = dmx_data.lock();
                        if let Some(universe_data) = data.get_mut(&universe) {
                            universe_data[(channel - 1) as usize] = value;
                            dirty_universes.insert(universe);
                        }
                    }
                }
                // Transmit what changed, and keep-alives for what did not
                _ = interval.tick() => {
                    let now = Instant::now();
                    let data = dmx_data.lock();
                    for &universe in &config.universes {
                        if !schedule.due(universe, dirty_universes.contains(&universe), now) {
                            continue;
                        }
                        let Some(universe_data) = data.get(&universe) else {
                            continue;
                        };
                        let packet_data = with_start_code(universe_data);
                        // Multicast has no destination; unicast goes to
                        // each destination separately.
                        let targets: Vec<Option<SocketAddr>> = if config.multicast {
                            vec![None]
                        } else {
                            destinations.iter().copied().map(Some).collect()
                        };
                        for target in targets {
                            if let Err(e) = source.send(
                                &[universe],
                                &packet_data,
                                Some(config.priority),
                                target,
                                None, // sync address
                            ) {
                                debug!("sACN send error for universe {} to {:?}: {}", universe, target, e);
                            }
                        }
                        schedule.sent(universe, now);
                    }
                    dirty_universes.clear();
                }
            }
        }

        *running.lock() = false;
        let _ = event_tx
            .send(BridgeEvent::Disconnected {
                reason: Some("Sender stopped".to_string()),
            })
            .await;
    }
}

#[async_trait]
impl Bridge for SacnBridge {
    fn config(&self) -> &TraitBridgeConfig {
        &self.config
    }

    async fn start(&mut self) -> Result<mpsc::Receiver<BridgeEvent>> {
        if *self.running.lock() {
            return Err(BridgeError::Other("Bridge already running".to_string()));
        }

        let config = self.sacn_config.clone();
        let receives = config.mode != SacnMode::Sender;
        let sends = config.mode != SacnMode::Receiver;

        // Check the addresses before starting anything, so a typo fails the
        // start instead of leaving a bridge that sends or hears nothing.
        let bind_addr = match config.bind_address.as_deref().map(str::trim) {
            Some(text) if receives && !text.is_empty() => {
                parse_sacn_addr(text).ok_or_else(|| {
                    BridgeError::Other(format!("sACN bind address is not an IP address: {}", text))
                })?
            }
            _ => SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), ACN_SDT_MULTICAST_PORT),
        };
        let mut destinations = Vec::new();
        if sends && !config.multicast {
            for text in &config.unicast_destinations {
                let dest = parse_sacn_addr(text).ok_or_else(|| {
                    BridgeError::Other(format!(
                        "sACN unicast destination is not an IP address: {}",
                        text
                    ))
                })?;
                if dest.is_ipv6() {
                    return Err(BridgeError::Other(format!(
                        "sACN sends over IPv4 only, not to {}",
                        text
                    )));
                }
                destinations.push(dest);
            }
            if destinations.is_empty() {
                return Err(BridgeError::Other(
                    "sACN with multicast off needs at least one unicast destination".to_string(),
                ));
            }
        }
        if sends && config.priority > 200 {
            return Err(BridgeError::Other(format!(
                "sACN priority must be 0 to 200, not {}",
                config.priority
            )));
        }

        let (event_tx, event_rx) = mpsc::channel(100);
        // One stop signal that every task watches: a bidirectional bridge
        // runs a receiver and a sender, and both must keep running until
        // stop() (each used to get its own channel, and the receiver's was
        // dropped at once, which ended it as soon as it started).
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        self.shutdown_tx = Some(shutdown_tx);

        if receives {
            tokio::spawn(Self::run_receiver(
                config.clone(),
                bind_addr,
                event_tx.clone(),
                shutdown_rx.clone(),
                self.running.clone(),
            ));
        }
        if sends {
            let (send_tx, send_rx) = mpsc::channel(1000);
            self.send_tx = Some(send_tx);
            tokio::spawn(Self::run_sender(
                config,
                destinations,
                self.dmx_data.clone(),
                event_tx,
                send_rx,
                shutdown_rx,
                self.running.clone(),
            ));
        }

        info!(
            "sACN bridge started in {:?} mode for universes {:?}",
            self.sacn_config.mode, self.sacn_config.universes
        );
        Ok(event_rx)
    }

    async fn stop(&mut self) -> Result<()> {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        self.send_tx = None;
        *self.running.lock() = false;
        info!("sACN bridge stopped");
        Ok(())
    }

    async fn send(&self, msg: Message) -> Result<()> {
        // Handle SET messages to send DMX data
        if let Message::Set(set) = msg {
            if let Some((universe, channel)) =
                Self::parse_address(&self.sacn_config.namespace, &set.address)
            {
                let Some(dmx_value) = sacn_level(&set.value) else {
                    return Ok(());
                };

                // Check if this universe is configured
                if !self.sacn_config.universes.contains(&universe) {
                    return Ok(());
                }

                // Update local cache
                {
                    let mut data = self.dmx_data.lock();
                    if let Some(universe_data) = data.get_mut(&universe) {
                        universe_data[(channel - 1) as usize] = dmx_value;
                    }
                }

                // Send to sender task if in sender mode
                if let Some(ref tx) = self.send_tx {
                    let _ = tx.send((universe, channel, dmx_value)).await;
                }

                debug!(
                    "sACN: Set universe {} channel {} = {}",
                    universe, channel, dmx_value
                );
            }
        }
        Ok(())
    }

    fn is_running(&self) -> bool {
        *self.running.lock()
    }

    fn namespace(&self) -> &str {
        &self.sacn_config.namespace
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_defaults() {
        let config = SacnBridgeConfig::default();
        assert_eq!(config.mode, SacnMode::Receiver);
        assert_eq!(config.universes, vec![1]);
        assert_eq!(config.priority, 100);
        assert!(config.multicast);
    }

    #[test]
    fn test_address_parsing() {
        assert_eq!(
            SacnBridge::parse_address("/sacn", "/sacn/1/47"),
            Some((1, 47))
        );
        assert_eq!(
            SacnBridge::parse_address("/sacn", "/sacn/100/512"),
            Some((100, 512))
        );
        assert_eq!(SacnBridge::parse_address("/sacn", "/sacn/1/0"), None); // Channel 0 invalid
        assert_eq!(SacnBridge::parse_address("/sacn", "/sacn/1/513"), None); // Channel > 512
        assert_eq!(SacnBridge::parse_address("/sacn", "/dmx/1/47"), None); // Wrong namespace
        assert_eq!(SacnBridge::parse_address("/sacn", "/sacn1/47"), None); // No '/' after it
    }

    #[test]
    fn sent_data_starts_with_the_null_start_code() {
        let mut slots = [0u8; 512];
        slots[0] = 42;
        slots[511] = 7;
        let data = with_start_code(&slots);
        assert_eq!(data.len(), 513);
        assert_eq!(&data[..2], &[0x00, 42], "start code, then channel 1");
        assert_eq!(data[512], 7, "channel 512");
    }

    #[test]
    fn received_data_skips_the_start_code() {
        let slots = dmx_slots(&[0x00, 42, 9]).unwrap();
        assert_eq!(
            (slots[0], slots[1], slots[2]),
            (42, 9, 0),
            "channel 1 is the byte after the start code"
        );
        // Per-channel priority (0xDD) and other start codes are not levels.
        assert_eq!(dmx_slots(&[0xDD, 100, 100]), None);
        assert_eq!(dmx_slots(&[]), None);
    }

    #[test]
    fn addresses_without_a_port_use_the_sacn_port() {
        assert_eq!(
            parse_sacn_addr("10.0.0.20"),
            Some("10.0.0.20:5568".parse().unwrap())
        );
        assert_eq!(
            parse_sacn_addr(" 10.0.0.20:6000 "),
            Some("10.0.0.20:6000".parse().unwrap())
        );
        assert_eq!(parse_sacn_addr("::1"), Some("[::1]:5568".parse().unwrap()));
        assert_eq!(
            parse_sacn_addr("[::1]"),
            Some("[::1]:5568".parse().unwrap())
        );
        assert_eq!(parse_sacn_addr("lights.local"), None);
    }

    #[tokio::test]
    async fn a_bad_destination_or_priority_fails_the_start() {
        let start = |config: SacnBridgeConfig| async move {
            let mut bridge = SacnBridge::new(config);
            let started = bridge.start().await.map(|_| ());
            let _ = bridge.stop().await;
            started
        };
        let unicast = |destinations: &[&str]| SacnBridgeConfig {
            mode: SacnMode::Sender,
            multicast: false,
            unicast_destinations: destinations.iter().map(|d| d.to_string()).collect(),
            ..Default::default()
        };
        assert!(start(unicast(&["lights.local"])).await.is_err());
        assert!(start(unicast(&[])).await.is_err());
        assert!(start(unicast(&["::1"])).await.is_err());
        assert!(start(SacnBridgeConfig {
            mode: SacnMode::Sender,
            priority: 201,
            ..Default::default()
        })
        .await
        .is_err());
    }

    #[test]
    fn unchanged_universes_are_sent_again_about_once_a_second() {
        let mut schedule = SendSchedule::default();
        let t0 = Instant::now();
        assert!(
            !schedule.due(1, false, t0),
            "nothing set yet, nothing to keep alive"
        );
        assert!(schedule.due(1, true, t0));
        schedule.sent(1, t0);
        assert!(!schedule.due(1, false, t0 + Duration::from_millis(500)));
        assert!(schedule.due(1, false, t0 + KEEP_ALIVE));
        assert!(
            KEEP_ALIVE >= Duration::from_millis(800) && KEEP_ALIVE <= Duration::from_millis(1000)
        );
    }

    fn set(address: &str, value: Value) -> Message {
        Message::Set(SetMessage {
            address: address.into(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    }

    #[test]
    fn ints_are_levels_and_floats_are_fractions_as_in_4_5() {
        assert_eq!(sacn_level(&Value::Int(128)), Some(128));
        assert_eq!(sacn_level(&Value::Int(300)), Some(255));
        assert_eq!(sacn_level(&Value::Float(0.5)), Some(127));
        assert_eq!(sacn_level(&Value::Float(1.0)), Some(255));
        assert_eq!(sacn_level(&Value::Float(2.0)), Some(255));
        assert_eq!(sacn_level(&Value::Float(-1.0)), Some(0));
        assert_eq!(sacn_level(&Value::Float(f64::NAN)), None);
        assert_eq!(sacn_level(&Value::String("x".into())), None);
        assert_eq!(sacn_level(&Value::Bool(true)), None);
    }

    #[tokio::test]
    async fn sets_land_in_the_universe_with_the_4_5_value_rule() {
        let bridge = SacnBridge::new(SacnBridgeConfig::default());
        bridge
            .send(set("/sacn/1/1", Value::Float(0.5)))
            .await
            .unwrap();
        bridge
            .send(set("/sacn/1/2", Value::Int(200)))
            .await
            .unwrap();
        bridge
            .send(set("/sacn/1/2", Value::String("x".into())))
            .await
            .unwrap();
        let data = bridge.dmx_data.lock()[&1];
        assert_eq!(&data[..2], &[127, 200], "a string leaves channel 2 alone");
    }

    /// The sacn library binds a receiver to the sACN port 5568 on Linux and
    /// macOS whatever port it is given, so the network tests use that port,
    /// one at a time.
    static NETWORK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn sacn_port_on_loopback() -> SocketAddr {
        SocketAddr::new(Ipv4Addr::LOCALHOST.into(), ACN_SDT_MULTICAST_PORT)
    }

    /// The first SET event within a few seconds, skipping Connected.
    async fn next_set(events: &mut mpsc::Receiver<BridgeEvent>) -> Option<SetMessage> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Some(BridgeEvent::ToClasp(msg))) => {
                    if let Message::Set(set) = *msg {
                        return Some(set);
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => return None,
            }
        }
    }

    /// A bidirectional bridge receives: its receiver used to stop as soon as
    /// it started. Also checks channel 1 is read after the start code.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_bidirectional_bridge_receives() {
        let _one_at_a_time = NETWORK.lock().await;
        let mut bridge = SacnBridge::new(SacnBridgeConfig {
            mode: SacnMode::Bidirectional,
            ..Default::default()
        });
        let mut events = bridge.start().await.unwrap();
        // Let the receiver bind before sending.
        tokio::time::sleep(Duration::from_millis(300)).await;

        let sender = std::thread::spawn(move || {
            let mut source =
                SacnSource::with_ip("test", "0.0.0.0:0".parse().unwrap()).expect("source");
            source.register_universe(1).unwrap();
            let mut slots = [0u8; 512];
            slots[0] = 42;
            for _ in 0..40 {
                let _ = source.send(
                    &[1],
                    &with_start_code(&slots),
                    Some(100),
                    Some(sacn_port_on_loopback()),
                    None,
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let got = next_set(&mut events).await;
        bridge.stop().await.unwrap();
        sender.join().unwrap();
        let set = got.expect("the bidirectional receiver delivered data");
        assert_eq!(set.address, "/sacn/1/1");
        assert_eq!(set.value, Value::Int(42));
    }

    /// What a sender puts on the wire, read back with the sacn receiver: a
    /// null start code, then channel 1.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sender_puts_the_start_code_on_the_wire() {
        let _one_at_a_time = NETWORK.lock().await;
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let listener = std::thread::spawn(move || {
            let mut receiver = SacnReceiver::with_ip(
                SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), ACN_SDT_MULTICAST_PORT),
                None,
            )
            .expect("sACN receiver");
            receiver.listen_universes(&[1]).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(packets) = receiver.recv(Some(Duration::from_millis(100))) {
                    if let Some(p) = packets.into_iter().find(|p| p.universe == 1) {
                        let _ = got_tx.send(p.values);
                        return;
                    }
                }
            }
        });
        let mut bridge = SacnBridge::new(SacnBridgeConfig {
            mode: SacnMode::Sender,
            multicast: false,
            unicast_destinations: vec!["127.0.0.1".to_string()],
            ..Default::default()
        });
        let _events = bridge.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        bridge.send(set("/sacn/1/1", Value::Int(42))).await.unwrap();
        let values =
            tokio::task::spawn_blocking(move || got_rx.recv_timeout(Duration::from_secs(6)))
                .await
                .unwrap()
                .expect("the receiver got the sender's packet");
        bridge.stop().await.unwrap();
        listener.join().unwrap();
        assert_eq!(values.len(), 513);
        assert_eq!(&values[..2], &[0x00, 42]);
    }
}
