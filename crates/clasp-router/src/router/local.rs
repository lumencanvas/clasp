//! A client connection from inside the router's own process.

use crate::error::{Result, RouterError};
use clasp_transport::{channel_pair, ChannelConfig, ChannelEnd};
use std::net::SocketAddr;
use std::sync::Arc;

impl super::Router {
    /// True while the router serves: from when its listeners are up until
    /// it is stopped. [`connect_local`](Self::connect_local) works then.
    pub fn serving(&self) -> bool {
        *self.running.read()
    }

    /// Connect a client that runs in this process, such as a bridge its
    /// host runs. The connection is a session like any other: it says HELLO
    /// with its token, is held to its scopes and the router's limits, and
    /// the tap names it. Only the socket is missing, so it works whatever
    /// the router listens on, TLS or none. The router must be serving.
    ///
    /// Give the returned end to a client, as its transport.
    pub fn connect_local(&self) -> Result<ChannelEnd> {
        if !self.serving() {
            return Err(RouterError::Config("the router is not serving".into()));
        }
        let (client, (sender, receiver)) = channel_pair(ChannelConfig::default());
        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        let slot = self
            .connection_slot(addr)
            .ok_or_else(|| RouterError::Config("the router has no room for a client".into()))?;
        self.handle_connection(Arc::new(sender), receiver, addr, "local", slot);
        Ok(client)
    }
}
