//! The router's only handle on a connection's transport.
//!
//! Writing to it is private to the [`delivery`](super) module, so a frame
//! can reach a client only through the functions there, which apply the
//! session's scopes and the visibility policy. Code anywhere else in the
//! crate can ask whether the transport is connected, close it, or ping it,
//! and nothing more; a direct send elsewhere does not compile.

use bytes::Bytes;
use clasp_core::Message;
use clasp_transport::{DropPolicy, PushOutcome, Queued, TransportError, TransportSender};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use super::slashless::{self, Slashless, Spelled};
use crate::subscription::Subscription;
use crate::telemetry::SentTally;

pub(crate) struct Outbox {
    transport: Arc<dyn TransportSender>,
    /// Set once the client sends an address without its leading `/`.
    slashless: OnceLock<Box<Slashless>>,
    /// Where the connection came from, set when it is accepted.
    peer: OnceLock<crate::session::Peer>,
    /// Frames each way, for the console.
    traffic: super::traffic::Traffic,
    #[cfg(any(test, feature = "egress-oracle"))]
    oracle: OnceLock<audit::Binding>,
}

impl Outbox {
    pub(crate) fn new(transport: Arc<dyn TransportSender>) -> Self {
        Self {
            transport,
            slashless: OnceLock::new(),
            peer: OnceLock::new(),
            traffic: Default::default(),
            #[cfg(any(test, feature = "egress-oracle"))]
            oracle: OnceLock::new(),
        }
    }

    /// Record `message`, as the client sent it, before the router adds the
    /// leading `/` it left off any address. From the first message that
    /// lacks one (`lacks_slash`) on, each frame to the session is given back
    /// the client's spelling (see [`slashless`]); `existing` gives the
    /// subscriptions the session made before that.
    pub(crate) fn note_inbound(
        &self,
        message: &Message,
        lacks_slash: bool,
        existing: impl FnOnce() -> Vec<Subscription>,
    ) {
        let record = match self.slashless.get() {
            Some(record) => record,
            None if lacks_slash => self
                .slashless
                .get_or_init(|| Box::new(Slashless::begin(existing()))),
            None => return,
        };
        record.inbound(message);
    }

    fn spelled(&self, data: Bytes) -> Spelled {
        match self.slashless.get() {
            Some(record) => record.outbound(data),
            None => Spelled::AsIs(data),
        }
    }

    /// A second outbox on the same transport, for the session a connection
    /// opens. Only the delivery module creates sessions on a connection.
    pub(in crate::delivery) fn transport(&self) -> Arc<dyn TransportSender> {
        Arc::clone(&self.transport)
    }

    /// Where the connection came from, if recorded.
    pub(crate) fn peer(&self) -> Option<crate::session::Peer> {
        self.peer.get().copied()
    }

    /// Record where the connection came from. The first call wins.
    pub(crate) fn set_peer(&self, peer: crate::session::Peer) {
        let _ = self.peer.set(peer);
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.transport.is_connected()
    }

    pub(crate) async fn close(&self) -> Result<(), TransportError> {
        self.transport.close().await
    }

    /// A transport-level keepalive (a WebSocket ping), which carries no
    /// data.
    pub(crate) fn send_keepalive(&self) -> bool {
        self.transport.send_keepalive()
    }

    pub(crate) fn last_received(&self) -> Option<Instant> {
        self.transport.last_received()
    }

    /// What waits in the transport's outbound queue, if it has one.
    #[cfg_attr(not(feature = "metrics"), allow(dead_code))]
    pub(crate) fn queued(&self) -> Option<Queued> {
        self.transport.queued()
    }

    /// Count one frame the client sent.
    pub(crate) fn received(&self) {
        self.traffic.received();
    }

    /// Frames received from and sent to this connection so far.
    pub(crate) fn frames(&self) -> (u64, u64) {
        self.traffic.totals()
    }

    pub(in crate::delivery) async fn send(&self, data: Bytes) -> Result<(), TransportError> {
        #[cfg(any(test, feature = "egress-oracle"))]
        self.audit(&data);
        match self.spelled(data) {
            Spelled::AsIs(data) | Spelled::One(data) => self.send_frame(data).await,
            Spelled::Both { bare, slashed } => {
                self.send_frame(bare).await?;
                self.send_frame(slashed).await
            }
        }
    }

    async fn send_frame(&self, data: Bytes) -> Result<(), TransportError> {
        let bytes = data.len();
        self.transport.send(data).await?;
        self.traffic.sent();
        crate::telemetry::sent(bytes);
        Ok(())
    }

    pub(in crate::delivery) fn try_send(&self, data: Bytes) -> Result<(), TransportError> {
        #[cfg(any(test, feature = "egress-oracle"))]
        self.audit(&data);
        match self.spelled(data) {
            Spelled::AsIs(data) | Spelled::One(data) => self.try_send_frame(data),
            Spelled::Both { bare, slashed } => {
                self.try_send_frame(bare)?;
                self.try_send_frame(slashed)
            }
        }
    }

    fn try_send_frame(&self, data: Bytes) -> Result<(), TransportError> {
        let bytes = data.len();
        self.transport.try_send(data)?;
        self.traffic.sent();
        crate::telemetry::sent(bytes);
        Ok(())
    }

    /// Queue under `policy`, adding the frame to `tally` if it was queued.
    pub(in crate::delivery) fn try_send_classified(
        &self,
        data: Bytes,
        policy: DropPolicy,
        key: Option<Arc<str>>,
        tally: &mut SentTally,
    ) -> Result<PushOutcome, TransportError> {
        #[cfg(any(test, feature = "egress-oracle"))]
        self.audit(&data);
        match self.spelled(data) {
            Spelled::AsIs(data) | Spelled::One(data) => {
                self.try_send_frame_classified(data, policy, key, tally)
            }
            Spelled::Both { bare, slashed } => {
                let bare_key = slashless::bare_key(&key);
                self.try_send_frame_classified(bare, policy, bare_key, tally)?;
                self.try_send_frame_classified(slashed, policy, key, tally)
            }
        }
    }

    fn try_send_frame_classified(
        &self,
        data: Bytes,
        policy: DropPolicy,
        key: Option<Arc<str>>,
        tally: &mut SentTally,
    ) -> Result<PushOutcome, TransportError> {
        let bytes = data.len();
        let outcome = self.transport.try_send_classified(data, policy, key)?;
        if matches!(
            outcome,
            PushOutcome::Queued | PushOutcome::Coalesced | PushOutcome::DroppedOldest
        ) {
            self.traffic.sent();
            tally.add(bytes);
        }
        Ok(outcome)
    }
}

/// The egress oracle on the outbox: every frame written to a bound outbox
/// is checked against its session. Compiled into the router's tests and
/// into builds with the `egress-oracle` feature only.
#[cfg(any(test, feature = "egress-oracle"))]
mod audit {
    use super::Outbox;
    use crate::delivery::{oracle, policy::Policy};
    use crate::session::Session;
    use std::sync::{Arc, Weak};

    pub(crate) struct Binding {
        session: Weak<Session>,
        policy: Policy,
    }

    impl Outbox {
        /// Check every later frame against `session` and `policy`.
        pub(in crate::delivery) fn bind(&self, session: &Arc<Session>, policy: &Policy) {
            let _ = self.oracle.set(Binding {
                session: Arc::downgrade(session),
                policy: policy.clone(),
            });
        }

        pub(super) fn audit(&self, data: &[u8]) {
            let Some(binding) = self.oracle.get() else {
                return;
            };
            let Some(session) = binding.session.upgrade() else {
                return;
            };
            let Ok((message, _)) = clasp_core::codec::decode(data) else {
                return;
            };
            oracle::enforce(&message, &session, &binding.policy);
        }
    }
}

#[cfg(not(any(test, feature = "egress-oracle")))]
impl Outbox {
    #[inline(always)]
    pub(in crate::delivery) fn bind(
        &self,
        _session: &Arc<crate::session::Session>,
        _policy: &super::policy::Policy,
    ) {
    }
}
