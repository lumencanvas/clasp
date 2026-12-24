//! The router's WELCOME: what the client takes from it on each connection.

use clasp_core::WelcomeMessage;

use super::Clasp;

/// What the router said about itself in its WELCOME.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerInfo {
    /// The router's name.
    pub name: String,
    /// Its protocol version.
    pub version: u8,
    /// The features it lists: the signal types, `resume` (it has an event
    /// log, so a resumable subscription gets what it missed) and `getid`
    /// (it answers each GET with its own reply).
    pub features: Vec<String>,
}

impl ServerInfo {
    /// Whether the router lists `feature`.
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

impl Clasp {
    /// Take in a connection's WELCOME.
    pub(super) fn welcomed(&self, welcome: &WelcomeMessage) {
        *self.session_id.write() = Some(welcome.session.clone());
        *self.connected.write() = true;
        self.pending_gets.welcome(&welcome.features);
        self.subscriptions.forget_arrivals();
        *self.server.write() = Some(ServerInfo {
            name: welcome.name.clone(),
            version: welcome.version,
            features: welcome.features.clone(),
        });
        self.clock.write().process_sync(
            clasp_core::time::now(),
            welcome.time,
            welcome.time,
            clasp_core::time::now(),
        );
    }

    /// What the router said about itself when the client last connected,
    /// or `None` before the first connection. A reconnect may reach a
    /// router of another version, so read it again after one.
    pub fn server(&self) -> Option<ServerInfo> {
        self.server.read().clone()
    }
}
