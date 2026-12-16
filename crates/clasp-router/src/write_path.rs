//! What a write passes before it is stored, whichever way it comes in.
//!
//! A CLASP SET, a SET inside a BUNDLE, an MQTT PUBLISH and an OSC message
//! are held to the same application write rules ([`WriteValidator`](crate::WriteValidator))
//! and pass the same signal transforms ([`SignalTransform`], LensVM). Before,
//! the transforms ran only for a plain SET, and OSC skipped the write
//! rules. Each is stored the same way, strict or not (see [`write_param`]),
//! and goes the same way once stored: see [`after_param_write`].

use std::borrow::Cow;
use std::sync::Arc;

use bytes::Bytes;
use clasp_core::state::UpdateError;
use clasp_core::SetMessage;

use crate::bus_interest::BusInterest;
use crate::delivery::Deliverer;
use crate::router::SignalTransform;
use crate::session::SessionId;
#[cfg(any(feature = "mqtt-server", feature = "osc-server"))]
pub(crate) use hooks::WriteHooks;

#[cfg(any(feature = "mqtt-server", feature = "osc-server"))]
mod hooks {
    use std::borrow::Cow;
    use std::sync::Arc;

    use clasp_core::{SetMessage, Value};

    use crate::router::{SignalTransform, WriteValidator};
    use crate::session::Session;
    use crate::state::RouterState;

    /// The router's write rules and transforms, shared with the adapters.
    #[derive(Clone, Default)]
    pub(crate) struct WriteHooks {
        pub(crate) validator: Option<Arc<dyn WriteValidator>>,
        pub(crate) transforms: Option<Arc<dyn SignalTransform>>,
    }

    impl WriteHooks {
        /// Whether the write rules allow `session` to write `value` at
        /// `address`; the reason if not. Rules see the value as sent, before
        /// any transform.
        pub(crate) fn validate(
            &self,
            address: &str,
            value: &Value,
            session: &Session,
            state: &RouterState,
        ) -> Result<(), String> {
            match &self.validator {
                Some(validator) => validator.validate_write(address, value, session, state),
                None => Ok(()),
            }
        }

        /// The SET to store: `set` with its value transformed, if a transform
        /// applies.
        pub(crate) fn transformed<'a>(&self, set: &'a SetMessage) -> Cow<'a, SetMessage> {
            super::transformed(self.transforms.as_ref(), set)
        }
    }
}

/// Why a param write was not stored.
#[derive(Debug)]
pub(crate) enum WriteRefused {
    /// The stored value refuses it: a revision mismatch, another session's
    /// lock, a limit.
    Update(UpdateError),
    /// A strict write the param buckets did not decide: NATS is down or
    /// slow, or every try lost a race to another writer.
    #[cfg_attr(not(feature = "nats"), allow(dead_code))]
    Unavailable(String),
}

/// Apply `set` for `writer` and deliver it to this pod's subscribers but
/// `exclude`: in the param buckets first if its address is strict (see
/// [`crate::param_store::strict`]), else in this pod's memory. The revision
/// it got and the encoded SET, for the bus (see [`after_param_write`]).
pub(crate) async fn write_param(
    set: &SetMessage,
    writer: &SessionId,
    exclude: Option<&SessionId>,
    bus: Option<&BusInterest>,
    deliverer: &Deliverer,
) -> Result<(u64, Option<Bytes>), WriteRefused> {
    #[cfg(feature = "nats")]
    if let Some(store) = bus
        .and_then(BusInterest::param_store)
        .filter(|store| store.is_strict(&set.address))
    {
        return store
            .write_strict(set, writer, exclude)
            .await
            .map(|(revision, frame)| (revision, Some(frame)));
    }
    #[cfg(not(feature = "nats"))]
    let _ = bus;
    deliverer
        .write_param(set, writer, exclude)
        .map_err(WriteRefused::Update)
}

/// What follows an applied param write, whichever way it came in: other
/// pods hear of it (`frame` is the stored SET, with its revision; there is
/// none when the store kept the write to itself), and rules run. Skipped
/// on the in-process default bus (not active), so a single node only runs
/// the rules. The receiving pod applies it revision-aware and re-matches it
/// against its own subscriptions.
pub(crate) async fn after_param_write(
    set: &SetMessage,
    frame: Option<bytes::Bytes>,
    writer: &str,
    bus: Option<&BusInterest>,
    deliverer: &Deliverer,
) {
    if let (Some(bus), Some(bytes)) = (bus.filter(|bus| bus.is_active()), frame) {
        bus.publish(&set.address, bytes).await;
    }
    #[cfg(feature = "rules")]
    deliverer
        .trigger_rules(
            &set.address,
            &set.value,
            clasp_core::SignalType::Param,
            writer,
            bus,
        )
        .await;
    #[cfg(not(feature = "rules"))]
    let _ = (writer, deliverer);
}

/// `set` with its value replaced by what `transforms` makes of it, or
/// `set` itself when no transform applies.
pub(crate) fn transformed<'a>(
    transforms: Option<&Arc<dyn SignalTransform>>,
    set: &'a SetMessage,
) -> Cow<'a, SetMessage> {
    match transforms.and_then(|t| t.transform(&set.address, &set.value)) {
        Some(value) => Cow::Owned(SetMessage {
            value,
            ..set.clone()
        }),
        None => Cow::Borrowed(set),
    }
}

/// Before a conditional SET (one with a `revision`), read the param in from
/// the cluster's buckets, if there are any, when this pod's copy may be
/// older than theirs: it holds none, or holds one that no bus subject of its
/// own covers, so other pods' writes to it never reached it. Without the
/// read the SET would be checked against that copy, or pass as the first
/// write of a new param. A pod holds none when it never had interest in the
/// address, or when the interest-scoped cache dropped it (see
/// [`crate::param_store`]). A copy under a held subject is checked as held:
/// the bus brings it other pods' writes sooner than the buckets do. Two pods
/// can still both pass the same revision; a strict param does not need the
/// read, its write is checked against the buckets themselves (see
/// [`crate::param_store::strict`]).
pub(crate) async fn read_for_condition(
    set: &SetMessage,
    state: &crate::state::RouterState,
    bus: &BusInterest,
) {
    #[cfg(feature = "nats")]
    if set.revision.is_some() {
        if let Some(store) = bus.param_store() {
            if store.is_strict(&set.address) {
                return;
            }
            if state.get_state(&set.address).is_none() || !bus.holds(&set.address) {
                store.read_through(&set.address).await;
            }
        }
    }
    #[cfg(not(feature = "nats"))]
    let _ = (set, state, bus);
}
