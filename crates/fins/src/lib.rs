//! Omron PLCs over FINS, the protocol CX-Programmer, Sysmac Studio and
//! most HMIs use to read and write a CPU's memory.
//!
//! FINS reaches a CS1, CJ1, CJ2, CP1, CP2, NJ or NX CPU through its
//! Ethernet port, by memory area: CIO, work (`W`), holding (`H`),
//! auxiliary (`A`), data memory (`D`), extended data memory (`E`), timers
//! and counters. This crate speaks FINS/UDP and FINS/TCP.
//!
//! ```no_run
//! # async fn run() -> Result<(), fins::Error> {
//! use fins::{Address, Area, Client, Options};
//!
//! let mut plc = Client::connect("192.168.250.1:9600", Options::default()).await?;
//! let speed = plc.read_words(Area::Dm, 100, 2).await?;
//! // A 32-bit value is two words, the low one first, as the CPU holds it.
//! let speed = u32::from(speed[0]) | u32::from(speed[1]) << 16;
//! plc.write_bits(Area::Work, 10, 3, &[true]).await?;
//!
//! // Or by the address a PLC programmer writes.
//! let at = Address::parse("D200").unwrap();
//! let setpoint = plc.read_words(at.area, at.word, 1).await?;
//! # Ok(())
//! # }
//! ```
//!
//! Every frame carries FINS node numbers. Over FINS/TCP the PLC gives
//! this computer one when it connects; over FINS/UDP the client takes the
//! last number of each side's IP address, as an Omron port set for
//! automatic address conversion expects, unless [`Options`] names them.
//! Words are big endian, and strings hold their first character in a
//! word's high byte.
//!
//! The `server` feature adds a small PLC in memory ([`server::Server`])
//! to test against.

#![forbid(unsafe_code)]

mod area;
mod client;
mod error;
mod frame;
#[cfg(feature = "server")]
pub mod server;

pub use area::{Address, Area, LAST_BANK};
pub use client::{Client, Controller, Options, Transport, MAX_READ, MAX_WRITE};
pub use error::Error;
pub use frame::Node;
