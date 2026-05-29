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
//! ([`subject`]). The NATS implementation builds on these behind a `nats`
//! feature.

pub mod bus;
#[cfg(feature = "nats")]
pub mod nats;
pub mod subject;

pub use bus::{BusError, BusResult, InboundSignal, LocalSignalBus, SignalBus};
#[cfg(feature = "nats")]
pub use nats::NatsSignalBus;
pub use subject::{
    decode_segment, encode_segment, publish_subject, subscribe_interest, SubjectInterest,
    DEFAULT_SUBJECT_ROOT,
};
