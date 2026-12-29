//! The bridges the relay runs: read from their file at start, started once
//! the router serves, changed from the console, stopped first on the way
//! out so their ports and devices are given back.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use clasp_bridge_host::{BridgeTokens, BridgesFile, Host, HostedBridge};
use clasp_router::Router;

use crate::config::RelayConfig;

/// The tokens bridges connect with, when the relay checks tokens. Made
/// before the validator chain, which checks them.
pub fn tokens(config: &RelayConfig) -> Option<Arc<BridgeTokens>> {
    (config.auth_port.is_some() && super::file(config).is_some())
        .then(|| Arc::new(BridgeTokens::default()))
}

/// The bridges the relay runs.
pub struct Hosting {
    host: Arc<Host>,
    tokens: Option<Arc<BridgeTokens>>,
    path: PathBuf,
    /// The bridges as set, secrets and all. The host is told the latest.
    set: Mutex<Vec<HostedBridge>>,
    /// Held while the host is told, so two changes in quick succession
    /// apply one after the other, each with the set as it is when its turn
    /// comes: the older can never be applied last.
    applying: tokio::sync::Mutex<()>,
}

impl Hosting {
    /// Read the bridges and start them once `router` serves. A file that
    /// cannot be read stops the relay; a bridge that cannot run does not.
    pub fn start(
        config: &RelayConfig,
        router: &Arc<Router>,
        tokens: Option<Arc<BridgeTokens>>,
    ) -> Result<Option<Arc<Self>>> {
        let Some(path) = super::file(config) else {
            return Ok(None);
        };
        let bridges = BridgesFile::read(&path)
            .map_err(anyhow::Error::msg)
            .context("the bridges file could not be read")?
            .bridges;
        let host = Arc::new(Host::new(super::connect::connect(
            Arc::clone(router),
            tokens.clone(),
        )));
        let hosting = Arc::new(Self {
            host,
            tokens,
            path,
            set: Mutex::new(bridges),
            applying: tokio::sync::Mutex::new(()),
        });
        if !hosting.set.lock().unwrap().is_empty() {
            tracing::info!(
                "Bridges: {} in {}",
                hosting.set.lock().unwrap().len(),
                hosting.path.display()
            );
        }
        let starting = Arc::clone(&hosting);
        let router = Arc::clone(router);
        tokio::spawn(async move {
            while !router.serving() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            starting.tell_host();
        });
        Ok(Some(hosting))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    pub fn bridges(&self) -> Vec<HostedBridge> {
        self.set.lock().unwrap().clone()
    }

    /// Have the host run the bridges as set now. Changes made in quick
    /// succession each tell it in turn; the set is read once a turn comes,
    /// so the last to apply has the latest set.
    fn tell_host(self: &Arc<Self>) {
        let hosting = Arc::clone(self);
        tokio::spawn(async move {
            let _turn = hosting.applying.lock().await;
            let latest = hosting.bridges();
            hosting.host.apply(latest.clone()).await;
            // A bridge removed or switched off has stopped: its token goes.
            if let Some(tokens) = &hosting.tokens {
                let running: Vec<&str> = latest
                    .iter()
                    .filter(|b| b.enabled)
                    .map(|b| b.id.as_str())
                    .collect();
                tokens.keep_only(&running);
            }
        });
    }

    /// Change the set with `change`, check it, write it to the file and run
    /// it. Nothing changes if any step before the run fails.
    pub fn change<T>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Vec<HostedBridge>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut set = self.set.lock().unwrap();
        let mut next = set.clone();
        let out = change(&mut next)?;
        check_changed(&set, &next)?;
        BridgesFile {
            bridges: next.clone(),
        }
        .write(&self.path)?;
        *set = next;
        drop(set);
        self.tell_host();
        Ok(out)
    }

    /// Stop every bridge, giving back its ports and devices.
    pub async fn shutdown(&self) {
        self.host.shutdown().await;
    }
}

/// Most bridges one relay keeps.
const MOST_BRIDGES: usize = 64;

/// Check the bridges that are new or changed, and that ids stay unique and
/// no two gateways share a namespace. A bridge that was already there is
/// not checked again, so one this build cannot run does not hold up
/// changes to the others.
fn check_changed(before: &[HostedBridge], after: &[HostedBridge]) -> Result<(), String> {
    if after.len() > MOST_BRIDGES {
        return Err(format!("A relay runs at most {MOST_BRIDGES} bridges."));
    }
    let mut ids = std::collections::HashSet::new();
    for bridge in after {
        if !ids.insert(bridge.id.as_str()) {
            return Err(format!("Two bridges have the id {}.", bridge.id));
        }
        if !before.contains(bridge) {
            bridge.check().map_err(|e| e.to_string())?;
            if let Some(why) = clasp_bridge_host::namespace_taken(bridge, after) {
                return Err(why);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge(id: &str, protocol: &str) -> HostedBridge {
        serde_json::from_value(serde_json::json!({"id": id, "protocol": protocol})).unwrap()
    }

    #[test]
    fn only_new_or_changed_bridges_are_checked() {
        let stuck = bridge("old", "telex");
        let before = vec![stuck.clone()];
        assert!(check_changed(&before, &[stuck.clone(), bridge("desk", "osc")]).is_ok());
        let err = check_changed(&before, &[stuck, bridge("new", "telex")]).unwrap_err();
        assert!(err.contains("telex"), "{err}");
        let twice = [bridge("a", "osc"), bridge("a", "mqtt")];
        assert!(check_changed(&[], &twice)
            .unwrap_err()
            .contains("Two bridges"));
    }

    #[test]
    fn two_gateways_may_not_share_a_namespace() {
        let gateway = |id: &str, protocol: &str, ns: &str| -> HostedBridge {
            serde_json::from_value(serde_json::json!({
                "id": id, "protocol": protocol, "addr": "127.0.0.1:1102",
                "options": {"namespace": ns, "points": [{"name": "temp", "source": "DB1.DBD0", "type": "real"}]}
            }))
            .unwrap()
        };
        let line1 = gateway("line1", "s7", "/plant/line1");
        let before = vec![line1.clone()];
        let err = check_changed(
            &before,
            &[line1.clone(), gateway("plc", "s7", "/plant/line1")],
        )
        .unwrap_err();
        assert!(
            err.contains("bridge line1 publishes in /plant/line1"),
            "{err}"
        );
        assert!(check_changed(&before, &[line1, gateway("plc", "s7", "/plant/s7")]).is_ok());
    }
}
