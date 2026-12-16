//! The router's only handle on a connection's transport.
//!
//! Writing to it is private to the [`delivery`](super) module, so a frame
//! can reach a client only through the functions there, which apply the
//! session's scopes and the visibility policy. Code anywhere else in the
//! crate can ask whether the transport is connected, close it, or ping it,
//! and nothing more; a direct send elsewhere does not compile.

use bytes::Bytes;
use clasp_transport::{DropPolicy, PushOutcome, Queued, TransportError, TransportSender};
use std::sync::Arc;
use std::time::Instant;

use crate::telemetry::SentTally;

pub(crate) struct Outbox {
    transport: Arc<dyn TransportSender>,
    #[cfg(any(test, feature = "egress-oracle"))]
    oracle: std::sync::OnceLock<audit::Binding>,
}

impl Outbox {
    pub(crate) fn new(transport: Arc<dyn TransportSender>) -> Self {
        Self {
            transport,
            #[cfg(any(test, feature = "egress-oracle"))]
            oracle: std::sync::OnceLock::new(),
        }
    }

    /// A second outbox on the same transport, for the session a connection
    /// opens. Only the delivery module creates sessions on a connection.
    pub(in crate::delivery) fn transport(&self) -> Arc<dyn TransportSender> {
        Arc::clone(&self.transport)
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

    pub(in crate::delivery) async fn send(&self, data: Bytes) -> Result<(), TransportError> {
        #[cfg(any(test, feature = "egress-oracle"))]
        self.audit(&data);
        let bytes = data.len();
        self.transport.send(data).await?;
        crate::telemetry::sent(bytes);
        Ok(())
    }

    pub(in crate::delivery) fn try_send(&self, data: Bytes) -> Result<(), TransportError> {
        #[cfg(any(test, feature = "egress-oracle"))]
        self.audit(&data);
        let bytes = data.len();
        self.transport.try_send(data)?;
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
        let bytes = data.len();
        let outcome = self.transport.try_send_classified(data, policy, key)?;
        if matches!(
            outcome,
            PushOutcome::Queued | PushOutcome::Coalesced | PushOutcome::DroppedOldest
        ) {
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
