//! Bridges the host runs against its own router, managed from the console.
//! The host keeps them (the relay in a file), runs them and knows how each
//! is doing; the console checks who may change them and audits each change.

use clasp_bridge_host::{BridgeStatus, Devices, HostedBridge, Phase, ProtocolInfo, Reach};
use serde::Serialize;

use crate::history_host::Answer;

/// One bridge as the console shows it.
#[derive(Clone, Debug, Serialize)]
pub struct BridgeView {
    /// Its settings, secret options shown as `clasp_bridge_host::kept()`.
    pub settings: HostedBridge,
    /// How it is doing. `None` before the host has started any bridge.
    pub status: Option<BridgeStatus>,
}

/// What a bridge would open, and what stands in its way now.
#[derive(Clone, Debug, Serialize)]
pub struct BridgeCheck {
    #[serde(flatten)]
    pub reach: Reach,
    /// The address it listens on is taken now: by another bridge, named,
    /// or by another program. Saving is still allowed; it keeps trying.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
}

/// Whether `bridge` is up, or on its way up, listening as `reach` says.
fn holds(bridge: &BridgeView, reach: &Reach) -> bool {
    bridge.status.as_ref().is_some_and(|s| {
        s.reach.listens == reach.listens
            && matches!(s.phase, Phase::Running { .. } | Phase::Starting { .. })
    })
}

/// A host that runs bridges.
pub trait HostBridges: Send + Sync + 'static {
    /// Where the bridges are kept, for the page to name.
    fn file(&self) -> Option<String>;

    /// Every bridge, in order, secrets hidden.
    fn list(&self) -> Vec<BridgeView>;

    /// Add `bridge`, or replace the one with its id. Secret options shown
    /// as kept keep the value the host has. BridgeCheck before it is saved;
    /// the error says why it was not.
    fn save(&self, bridge: HostedBridge) -> Result<(), String>;

    /// Remove bridge `id`. False if there was none.
    fn remove(&self, id: &str) -> Result<bool, String>;

    /// Stop bridge `id` and start it again. False if it is not running.
    fn restart(&self, id: &str) -> bool;

    /// The protocols this host can bridge.
    fn protocols(&self) -> Vec<ProtocolInfo> {
        clasp_bridge_host::protocols()
    }

    /// Serial and MIDI ports a bridge could use.
    fn devices(&self) -> Devices {
        clasp_bridge_host::devices()
    }

    /// Put back into `bridge` the secret options it shows as kept, from
    /// the host's own copy of the bridge with its id, so it can be checked
    /// as it would be saved. The default has no copy and refuses them.
    fn keep_secrets(&self, bridge: &mut HostedBridge) -> Result<(), String> {
        bridge.keep_secrets_from(None)
    }

    /// What `bridge` would open, or why it could not run, and whether the
    /// address it listens on is taken now. Nothing stays open: the address
    /// is tried and let go.
    fn check(&self, bridge: &HostedBridge) -> Result<BridgeCheck, String> {
        let mut bridge = bridge.clone();
        self.keep_secrets(&mut bridge)?;
        bridge.check().map_err(|e| e.to_string())?;
        let all = self.list();
        let others: Vec<HostedBridge> = all.iter().map(|b| b.settings.clone()).collect();
        if let Some(why) = clasp_bridge_host::namespace_taken(&bridge, &others) {
            return Err(why);
        }
        let reach = bridge.reach();
        let Some(listens) = reach.listens.clone() else {
            return Ok(BridgeCheck { reach, taken: None });
        };
        // Running already on this address, it holds the port itself.
        let mine = all
            .iter()
            .any(|b| b.settings.id == bridge.id && holds(b, &reach));
        let taken = if mine {
            None
        } else {
            all.iter()
                .find(|b| b.settings.id != bridge.id && holds(b, &reach))
                .map(|b| {
                    format!(
                        "{listens} is taken now: bridge {} listens there",
                        b.settings.id
                    )
                })
                .or_else(|| clasp_bridge_host::port_taken(&reach))
        };
        Ok(BridgeCheck { reach, taken })
    }

    /// Look through the device `bridge` connects to for points, at `at`
    /// (a source; the device's top when `None`), as the bridge would
    /// connect: secret options shown as kept are filled in from the
    /// host's copy first. The answer is `clasp_industrial::Browsed` as
    /// JSON.
    fn browse(&self, bridge: &HostedBridge, at: Option<String>) -> Answer<serde_json::Value> {
        let mut bridge = bridge.clone();
        let kept = self.keep_secrets(&mut bridge);
        Box::pin(async move {
            kept?;
            clasp_bridge_host::browse(&bridge, at.as_deref()).await
        })
    }
}
