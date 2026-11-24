//! Signal bus abstraction for CLASP.
//!
//! The signal bus is how real-time signals (Events, Streams, Gestures,
//! Timelines, and immediate Param-change notifications) reach subscribers. In
//! the default single-process build this is in-memory and dependency-free. For
//! a symmetric cluster, the same trait is implemented over NATS so a signal
//! published on one pod reaches subscribers on another (scaling plan Phase 3).
//!
//! This crate provides the [`SignalBus`] trait with the in-process
//! [`LocalSignalBus`] default, plus the address-to-subject mapping
//! ([`subject`]) and the [`SignalDeduper`] that a transport delivering once per
//! matching subscription uses to forward each signal once. The NATS
//! implementation builds on these behind a `nats` feature.

pub mod bus;
pub mod dedup;
#[cfg(feature = "nats")]
pub mod nats;
pub mod subject;

/// The NATS client crate, re-exported so a caller can build the
/// `async_nats::ConnectOptions` taken by
/// [`NatsSignalBus::connect_with_options`] without a dependency of its own on
/// a matching version.
#[cfg(feature = "nats")]
pub use async_nats;
pub use bus::{BusError, BusResult, InboundSignal, LocalSignalBus, SignalBus};
pub use dedup::{SignalDeduper, DEFAULT_DEDUP_MAX_ORIGINS, DEFAULT_DEDUP_WINDOW};
#[cfg(feature = "nats")]
pub use nats::NatsSignalBus;
pub use subject::{
    decode_segment, encode_segment, publish_subject, subscribe_interest, SubjectInterest,
    DEFAULT_SUBJECT_ROOT,
};
