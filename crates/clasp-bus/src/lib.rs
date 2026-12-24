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
//!
//! [`delivery`] holds the per-pod direct-delivery mailbox: the subject one pod
//! publishes to in order to hand a frame to a session held by another pod, and
//! the envelope that carries it (scaling plan Phase 4).

pub mod bus;
pub mod dedup;
pub mod delivery;
#[cfg(feature = "nats")]
pub mod jetstream;
#[cfg(feature = "nats")]
pub mod nats;
#[cfg(feature = "nats")]
pub mod param_kv;
pub mod state_sync;
pub mod subject;
pub mod subject_set;

/// The NATS client crate, re-exported so a caller can build the
/// `async_nats::ConnectOptions` taken by
/// [`NatsSignalBus::connect_with_options`] without a dependency of its own on
/// a matching version.
#[cfg(feature = "nats")]
pub use async_nats;
pub use bus::{BusError, BusHealth, BusResult, InboundSignal, LocalSignalBus, SignalBus};
pub use dedup::{SignalDeduper, DEFAULT_DEDUP_MAX_ORIGINS, DEFAULT_DEDUP_WINDOW};
pub use delivery::{
    delivery_subject, is_delivery_subject, pod_mailbox, pod_token, session_pod_token,
    DeliveryEnvelope, DeliveryError, DELIVERY_SUBJECT_ROOT, DELIVERY_VERSION,
    MAX_DELIVERY_TARGET_LEN, POD_TOKEN_LEN,
};
#[cfg(feature = "nats")]
pub use jetstream::{JetStreamLog, JetStreamLogConfig, LogBounds, LogEntry};
#[cfg(feature = "nats")]
pub use nats::NatsSignalBus;
#[cfg(feature = "nats")]
pub use param_kv::{KvEntry, KvLock, KvValue, ParamKv, ParamKvConfig, PutOutcome, Scan};
pub use state_sync::{
    is_pod_beat_subject, is_state_reply_subject, is_state_request_subject, is_state_sync_subject,
    state_reply_subject, PodBeat, StateEntry, StateReply, StateRequest, StateSyncError,
    POD_BEAT_SUBJECT, STATE_REQUEST_SUBJECT, STATE_SUBJECT_ROOT, STATE_SYNC_VERSION,
};
pub use subject::{
    decode_segment, encode_segment, publish_subject, subject_pattern, subscribe_interest,
    SubjectInterest, DEFAULT_SUBJECT_ROOT,
};
pub use subject_set::{subject_covers, SubjectSet};
