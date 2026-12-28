//! MTConnect, the read-only standard for what a machine tool is doing:
//! an agent serves each machine's device model (the probe) and its
//! observations (current and sample) as XML over HTTP.
//!
//! ```no_run
//! # async fn run() -> Result<(), mtconnect::Error> {
//! use std::time::Duration;
//! use mtconnect::{Client, Value};
//!
//! let agent = Client::new("http://10.0.0.20:5000", Duration::from_secs(5))?;
//! let probe = agent.probe().await?;
//! for device in probe.devices.iter().filter(|d| !d.agent) {
//!     println!("{}: {} data items", device.name, device.data_items.len());
//! }
//!
//! // The latest of everything, then what changed since.
//! let now = agent.current().await?;
//! let mut next = now.header.next_sequence;
//! let changed = agent.sample(next, 1000).await?;
//! for o in &changed.observations {
//!     if let Value::Number(n) = o.value {
//!         println!("{} = {n}", o.data_item_id);
//!     }
//! }
//! next = changed.header.next_sequence;
//! # let _ = next;
//! # Ok(())
//! # }
//! ```
//!
//! [`Client::stream`] asks the agent to keep answering instead: it sends
//! what changed as it changes, at most every interval, and a heartbeat
//! when nothing does.
//!
//! Elements are matched by local name, so documents of every MTConnect
//! version read the same. The `server` feature adds a small agent in
//! memory ([`server::Agent`]) to test against.

#![forbid(unsafe_code)]

mod client;
mod error;
mod model;
#[cfg(feature = "server")]
pub mod server;
mod stream;
mod streams;
mod xml;

pub use client::{Client, COUNT};
pub use error::Error;
pub use model::{parse_probe, Category, DataItem, Device, Probe};
pub use stream::Stream;
pub use streams::{parse_streams, Condition, Header, Level, Observation, Streams, Value};

#[cfg(test)]
mod tests;
