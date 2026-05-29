//! Signal bus abstraction for CLASP.
//!
//! The signal bus is how real-time signals (Events, Streams, Gestures,
//! Timelines, and immediate Param-change notifications) reach subscribers. In
//! the default single-process build this is in-memory and dependency-free. For
//! a symmetric cluster, the same trait is implemented over NATS so a signal
//! published on one pod reaches subscribers on another (scaling plan Phase 3).
//!
//! This crate currently provides the address-to-subject mapping
//! ([`subject`]); the `SignalBus` trait and its in-process and NATS
//! implementations build on top of it.

pub mod subject;

pub use subject::{
    decode_segment, encode_segment, publish_subject, subscribe_interest, SubjectInterest,
    DEFAULT_SUBJECT_ROOT,
};
