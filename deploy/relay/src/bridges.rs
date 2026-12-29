//! Protocol bridges the relay runs against its own router, for when the
//! relay is the machine on the lighting network or holds the USB devices.
//! Each bridge is a client of the router over an in-process connection,
//! held to its namespace by a token of its own when the relay checks
//! tokens. They are kept in a file (`--bridges`, or `bridges.json` in the
//! console's data folder) that the console's Bridges page writes.

use std::path::PathBuf;

use crate::config::RelayConfig;

#[cfg(feature = "bridges")]
mod connect;
#[cfg(feature = "bridges")]
mod hosting;
#[cfg(all(feature = "bridges", feature = "console"))]
pub(crate) mod page;

#[cfg(feature = "bridges")]
pub use hosting::{tokens, Hosting};

/// The file of bridges: `--bridges`, else the console's when it is on.
pub fn file(config: &RelayConfig) -> Option<PathBuf> {
    match &config.bridges {
        Some(path) => Some(path.clone()),
        None if config.console.console => Some(config.console.console_data.join("bridges.json")),
        None => None,
    }
}

/// Refuse `--bridges` on a build that cannot run them.
pub fn refuse_without_feature(config: &RelayConfig) -> anyhow::Result<()> {
    if config.bridges.is_some() && !cfg!(feature = "bridges") {
        anyhow::bail!("this relay was built without bridges; rebuild with the `bridges` feature");
    }
    Ok(())
}
