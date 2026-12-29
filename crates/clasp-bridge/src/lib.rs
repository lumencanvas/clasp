//! CLASP Protocol Bridges
//!
//! Provides bidirectional bridges between CLASP and various protocols:
//!
//! ## Legacy Creative Protocols
//! - OSC (Open Sound Control)
//! - MIDI (Musical Instrument Digital Interface)
//! - Art-Net (Ethernet DMX)
//! - sACN/E1.31 (Streaming ACN)
//! - DMX-512 (via USB interfaces)
//!
//! ## Modern Protocols
//! - MQTT (IoT messaging)
//! - WebSocket (real-time bidirectional)
//! - Socket.IO (event-based WebSocket)
//! - HTTP/REST (request-response API)

pub mod error;
pub mod factory;
pub mod mapping;
pub mod traits;
pub mod transform;

#[cfg(feature = "osc")]
pub mod osc;

#[cfg(feature = "midi")]
pub mod midi;

#[cfg(feature = "artnet")]
pub mod artnet;

#[cfg(feature = "dmx")]
pub mod dmx;

#[cfg(feature = "sacn")]
pub mod sacn;

#[cfg(feature = "mqtt")]
pub mod mqtt;

#[cfg(feature = "websocket")]
pub mod websocket;

#[cfg(feature = "socketio")]
pub mod socketio;

#[cfg(feature = "http")]
pub mod http;
#[cfg(feature = "http")]
mod http_guard;

pub use error::{BridgeError, Result};
pub use factory::{create_bridge, BridgeSpec};
pub use mapping::{AddressMapping, ValueTransform};
pub use traits::{Bridge, BridgeConfig, BridgeEvent};
pub use transform::{Aggregator, AggregatorState, Condition, CurveType, Transform, TransformState};

#[cfg(feature = "osc")]
pub use osc::{OscBridge, OscBridgeConfig};

#[cfg(feature = "midi")]
pub use midi::{MidiBridge, MidiBridgeConfig};

#[cfg(feature = "artnet")]
pub use artnet::{ArtNetBridge, ArtNetBridgeConfig};

#[cfg(feature = "dmx")]
pub use dmx::{DmxBridge, DmxBridgeConfig, DmxInterfaceType, PortInfo};

#[cfg(feature = "sacn")]
pub use sacn::{SacnBridge, SacnBridgeConfig, SacnMode};

#[cfg(feature = "mqtt")]
pub use mqtt::{MqttBridge, MqttBridgeConfig};

#[cfg(feature = "websocket")]
pub use websocket::{WebSocketBridge, WebSocketBridgeConfig, WsMessageFormat, WsMode};

#[cfg(feature = "socketio")]
pub use socketio::{SocketIOBridge, SocketIOBridgeConfig};

#[cfg(feature = "http")]
pub use http::{EndpointConfig, HttpBridge, HttpBridgeConfig, HttpMethod, HttpMode};
