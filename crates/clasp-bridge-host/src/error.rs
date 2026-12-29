//! What can go wrong running a bridge.

/// Why a bridge could not run, or stopped.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// The bridge's settings are wrong: no restart will fix it.
    #[error("{0}")]
    Config(String),
    /// The bridge did not start: a port in use, a device missing, a broker
    /// that does not answer. It may work on a later try.
    #[error("starting the bridge: {0}")]
    Start(String),
    /// The bridge could not reach the router, or lost it.
    #[error("the router: {0}")]
    Router(String),
    /// The bridge stopped by itself.
    #[error("the bridge stopped by itself")]
    Ended,
    /// The bridge did not stop cleanly.
    #[error("stopping the bridge: {0}")]
    Stop(String),
}

impl HostError {
    /// True when trying again cannot help until the settings change.
    pub fn is_config(&self) -> bool {
        matches!(self, Self::Config(_))
    }
}
