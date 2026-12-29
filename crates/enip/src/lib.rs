//! EtherNet/IP for Allen-Bradley Logix controllers: ControlLogix,
//! CompactLogix, GuardLogix and Micro800, read and written by tag name.
//!
//! EtherNet/IP carries CIP over TCP port 44818. This crate speaks its
//! explicit messages: a session, a CIP connection (Large Forward Open,
//! Forward Open, or unconnected messages when a controller takes no
//! connection), and the Logix services on tags. Reads of many tags are
//! packed into Multiple Service Packets, values too big for one message
//! come in fragments, and a bit of an integer is written on its own.
//!
//! ```no_run
//! # async fn run() -> Result<(), enip::Error> {
//! use enip::{Client, Options, TagPath, Value};
//!
//! // A CompactLogix is slot 0 behind its own Ethernet port; a
//! // ControlLogix CPU is in the slot it sits in.
//! let mut plc = Client::connect(("192.168.1.20", enip::PORT), Options::slot(0)).await?;
//! let speed = plc.read("Line1.Speed").await?;
//! plc.write("Setpoint", &Value::Real(42.5)).await?;
//! plc.write("Flags.3", &Value::Bool(true)).await?;
//!
//! let tags = [TagPath::parse("Count")?, TagPath::parse("Program:Main.Step")?];
//! for value in plc.read_many(&tags).await? {
//!     println!("{value:?}");
//! }
//! for tag in plc.tags().await? {
//!     println!("{} {}", tag.name, tag.ty);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Values are of the tag's own type: the controller refuses a write of
//! any other. A STRING is a structure; [`Value::as_string`] and
//! [`Value::string`] read and make one.
//!
//! The `server` feature adds a small controller in memory
//! ([`server::Server`]) to test against.

#![forbid(unsafe_code)]

mod batch;
mod cip;
mod client;
mod connection;
mod data;
mod encap;
mod error;
mod path;
#[cfg(feature = "server")]
pub mod server;
mod symbols;

pub use cip::service;
pub use client::{Answer, Client, Identity, Messaging, Options, PORT};
pub use data::{Type, Value, STRING_HANDLE, STRING_SIZE};
pub use error::{Error, Status};
pub use path::{Route, TagPath};
pub use symbols::{Member, Symbol, SymbolType, Template};
