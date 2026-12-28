//! Mitsubishi MELSEC PLCs over the MC protocol, which Mitsubishi also
//! calls SLMP.
//!
//! The MC protocol is how GX Works, HMIs and most third-party tools read and
//! write a MELSEC Q, L, iQ-R or iQ-F (FX5) CPU, or a CPU through its
//! Ethernet module, by device: inputs and outputs (`X`, `Y`), relays (`M`,
//! `L`, `B`), data, link and file registers (`D`, `W`, `R`, `ZR`), timers
//! and counters. This crate speaks the 3E and 4E frames, in binary and in
//! ASCII, over TCP and UDP.
//!
//! ```no_run
//! # async fn run() -> Result<(), melsec::Error> {
//! use melsec::{Address, Client, Device, Options, Series};
//!
//! // The port is the one the PLC's Ethernet settings open for MC protocol.
//! let mut plc = Client::connect("192.168.3.39:5000", Options::default()).await?;
//! let speed = plc.read_words(Device::D, 100, 2).await?;
//! let speed = u32::from(speed[0]) | u32::from(speed[1]) << 16;
//! plc.write_bits(Device::M, 10, &[true]).await?;
//!
//! // Or by the address a PLC programmer writes.
//! let at = Address::parse("D200", Series::Q).unwrap();
//! let setpoint = plc.read_words(at.device, at.number, 1).await?;
//! # Ok(())
//! # }
//! ```
//!
//! The PLC must allow it: in GX Works, open a port for "SLMP" or "MC
//! protocol" in the Ethernet settings, with the same code (binary or ASCII)
//! and transport as the [`Options`], and on a Q or L CPU allow "online
//! change" for writes. Words are little endian, and a 32-bit value is two
//! words, the low one first, as the CPU holds it.
//!
//! The `server` feature adds a small PLC in memory ([`server::Server`])
//! to test against.

#![forbid(unsafe_code)]

mod client;
mod device;
mod error;
mod frame;
#[cfg(feature = "server")]
pub mod server;

pub use client::{Client, Options, Transport, MAX_BITS, MAX_WORDS};
pub use device::{Address, Device, Notation, Series, MAX_Q_NUMBER};
pub use error::Error;
pub use frame::{Code, Frame, Target};
