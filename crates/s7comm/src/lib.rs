//! Siemens S7 PLCs over S7comm, the protocol behind PUT/GET.
//!
//! S7comm is how STEP 7, TIA Portal, HMIs and most third-party tools read
//! and write an S7-300, S7-400, S7-1200 or S7-1500 by address: inputs,
//! outputs, flags, data blocks, timers and counters. It runs over TCP port
//! 102 inside ISO transport (RFC 1006 and ISO 8073), which this crate
//! speaks too.
//!
//! ```no_run
//! # async fn run() -> Result<(), s7comm::Error> {
//! use s7comm::{Address, Area, Client, Options};
//!
//! // An S7-1200 or S7-1500 is rack 0, slot 1; an S7-300 is slot 2.
//! let mut plc = Client::connect(("192.168.0.10", s7comm::PORT), Options::rack_slot(0, 1)).await?;
//! let speed = plc.read_area(Area::DataBlock(1), 4, 4).await?;
//! let speed = f32::from_be_bytes(speed.try_into().unwrap());
//! plc.write_bit(Area::Flags, 10, 3, true).await?;
//!
//! // Or by the address a PLC programmer writes.
//! let at = Address::parse("DB1.DBW8").unwrap();
//! let setpoint = plc.read_area(at.area, at.start, at.size.bytes()).await?;
//! # Ok(())
//! # }
//! ```
//!
//! A CPU must allow it. On an S7-1200 or S7-1500, permit "PUT/GET
//! communication from remote partners" in the CPU's protection settings,
//! and turn off "optimized block access" in each data block read this
//! way. Values are big endian, as S7 CPUs hold them.
//!
//! The `server` feature adds a small PLC in memory ([`server::Server`])
//! to test against.

#![forbid(unsafe_code)]

mod address;
mod area;
mod client;
mod error;
mod frame;
mod pdu;
mod plan;
#[cfg(feature = "server")]
pub mod server;

pub use address::{Address, Size, MAX_OFFSET};
pub use area::Area;
pub use client::{Client, ConnectionType, Options, Read, Write, PORT};
pub use error::{Error, HeaderError, ItemError};
