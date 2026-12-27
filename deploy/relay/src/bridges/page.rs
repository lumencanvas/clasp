//! The console's Bridges page on the relay's bridges.

use std::sync::Arc;

use clasp_bridge_host::HostedBridge;
use clasp_console::{BridgeView, HostBridges};

use super::Hosting;

pub(crate) struct Page(pub Arc<Hosting>);

impl HostBridges for Page {
    fn file(&self) -> Option<String> {
        Some(self.0.path().display().to_string())
    }

    fn list(&self) -> Vec<BridgeView> {
        let statuses = self.0.host().statuses();
        self.0
            .bridges()
            .iter()
            .map(|bridge| BridgeView {
                settings: bridge.redacted(),
                status: statuses.iter().find(|s| s.id == bridge.id).cloned(),
            })
            .collect()
    }

    fn save(&self, mut bridge: HostedBridge) -> Result<(), String> {
        self.0.change(move |set| {
            let old = set.iter().position(|b| b.id == bridge.id);
            bridge.keep_secrets_from(old.map(|i| &set[i]))?;
            match old {
                Some(i) => set[i] = bridge,
                None => set.push(bridge),
            }
            Ok(())
        })
    }

    fn keep_secrets(&self, bridge: &mut HostedBridge) -> Result<(), String> {
        let set = self.0.bridges();
        bridge.keep_secrets_from(set.iter().find(|b| b.id == bridge.id))
    }

    fn remove(&self, id: &str) -> Result<bool, String> {
        if !self.0.bridges().iter().any(|b| b.id == id) {
            return Ok(false);
        }
        self.0.change(|set| {
            set.retain(|b| b.id != id);
            Ok(true)
        })
    }

    /// Called off the async threads, so it may wait for the bridge.
    fn restart(&self, id: &str) -> bool {
        tokio::runtime::Handle::current().block_on(self.0.host().restart(id))
    }
}
