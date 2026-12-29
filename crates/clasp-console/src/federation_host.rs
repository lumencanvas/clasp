//! A host that is a federation leaf says how its link to the hub is
//! doing, for the Federation page. The peers connected to this router (the
//! leaves, when it is a hub) come from the router itself.

use serde::Serialize;

/// The link from this site to its hub.
#[derive(Clone, Debug, Serialize)]
pub struct LeafLink {
    /// The hub's address, credentials removed.
    pub hub: String,
    /// This site's id at the hub.
    pub site_id: String,
    /// The namespaces this site declared.
    pub namespaces: Vec<String>,
    /// A token is given to the hub.
    pub token: bool,
    /// `connecting`, `connected`, `waiting` (to try again) or `stopped`.
    pub state: String,
    /// When it entered that state, in milliseconds since the epoch.
    pub since: u64,
    /// Failed attempts since the link was last up.
    pub attempts: u32,
    /// Why the last attempt or link ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hub_id: Option<String>,
    pub hub_namespaces: Vec<String>,
    /// Patterns whose snapshot the hub finished sending.
    pub synced: Vec<String>,
    /// Writes and events received from the hub.
    pub received: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_received: Option<u64>,
}

/// A host whose router is a federation leaf.
pub trait HostFederation: Send + Sync + 'static {
    fn leaf(&self) -> LeafLink;
}
