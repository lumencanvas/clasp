//! Announcing signals: what a client offers, with types, units and ranges.

use clasp_core::{AnnounceMessage, Message, SignalDefinition, Value};
use std::collections::HashMap;

use super::Clasp;
use crate::error::Result;

impl Clasp {
    /// Tell the router what signals this client offers under `namespace`:
    /// each one's address, type, data type, access and meta (unit, range,
    /// description). The router keeps them for QUERY, so consoles and other
    /// clients can list them without waiting for values. With tokens, each
    /// address needs a scope that may write it, or the router refuses the
    /// whole announcement.
    pub async fn announce(
        &self,
        namespace: &str,
        signals: Vec<SignalDefinition>,
        meta: Option<HashMap<String, Value>>,
    ) -> Result<()> {
        let message = Message::Announce(AnnounceMessage {
            namespace: namespace.to_string(),
            signals,
            meta,
        });
        self.send_message(&message).await
    }
}
