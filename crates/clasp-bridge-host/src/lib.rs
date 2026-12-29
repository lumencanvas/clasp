//! Run CLASP protocol bridges against a router.
//!
//! [`forward`] joins one bridge to a router client: what the bridge receives
//! from its protocol goes to the router, and what the router delivers under
//! the bridge's namespace goes out through the bridge, without the bridge's
//! own input coming back to it.
//!
//! [`Host`] runs a set of [`HostedBridge`]s: it starts each, starts a failed
//! one again after a growing wait, applies a changed set by restarting only
//! what changed, and reports each bridge's [`BridgeStatus`]. A router that
//! hosts bridges itself gives each one a client of its own, held to the
//! bridge's namespace by a [`BridgeTokens`] token.

mod activity;
mod clashes;
mod devices;
mod echoes;
mod error;
mod forward;
mod hello;
mod host;
mod hosted;
mod make;
mod namespaces;
mod protocols;
mod secrets;
mod status;
mod tokens;

#[cfg(test)]
mod fake;

pub use activity::{Activity, Counts, Link, Noted};
pub use clashes::{explain, port_taken};
/// The industrial gateways, for what they offer beside bridges, such as
/// looking through a device for points.
#[cfg(feature = "industrial")]
pub use clasp_industrial as industrial;
pub use devices::{devices, Devices, SerialPort};
pub use error::HostError;
pub use forward::{forward, forward_with, Forwarding};
pub use hello::{bridge_features, BRIDGE_FEATURE};
pub use host::{Backoff, Connect, Host, Identity, Make};
pub use hosted::{check_all, default_addr, is_secret_option, BridgesFile, HostedBridge, Reach};
pub use make::{browse, browses, create_bridge, protocol_names};
pub use namespaces::namespace_taken;
pub use protocols::{protocols, OptionInfo, ProtocolInfo};
pub use secrets::kept;
pub use status::{BridgeStatus, Phase};
pub use tokens::{scopes_for, BridgeTokens, TOKEN_PREFIX};
