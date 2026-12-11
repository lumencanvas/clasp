//! Frames for one session: replies to its requests, snapshots, notices.

use clasp_core::{codec, BundleMessage, ErrorMessage, Message, ParamValue, SnapshotMessage};
use clasp_transport::TransportError;
use std::borrow::Cow;
use tracing::{debug, warn};

use super::fanout::{describe, Judge};
use super::policy::Admit;
use super::{raw, Deliverer, Outbox};
use crate::session::Session;

/// Most params in one SNAPSHOT frame, to stay under the frame size limit.
const MAX_SNAPSHOT_CHUNK_SIZE: usize = 800;

impl Deliverer {
    /// As much of `message` as `session` may see: `None` if nothing of it.
    /// A message that carries no signal data passes unchanged.
    pub(crate) fn admit_message<'m>(
        &self,
        session: &Session,
        message: &'m Message,
    ) -> Option<Cow<'m, Message>> {
        match message {
            Message::Set(_) | Message::Publish(_) | Message::Logged(_) => {
                let (address, _, _) = describe(message)?;
                match Judge::new(&self.policy, address).admit(session, message) {
                    Admit::Deny => None,
                    Admit::AsIs => Some(Cow::Borrowed(message)),
                    Admit::Rewrite(rewrite) => Some(Cow::Owned(rewrite.apply(message))),
                }
            }
            Message::Snapshot(snapshot) => Some(Cow::Owned(Message::Snapshot(SnapshotMessage {
                params: self.policy.admit_params(session, snapshot.params.clone()),
            }))),
            Message::Result(result) => {
                let mut result = result.clone();
                result
                    .signals
                    .retain(|signal| self.policy.may_see(session, &signal.address));
                Some(Cow::Owned(Message::Result(result)))
            }
            Message::FederationSync(sync) => {
                let mut sync = sync.clone();
                sync.revisions
                    .retain(|address, _| self.policy.may_see(session, address));
                Some(Cow::Owned(Message::FederationSync(sync)))
            }
            Message::Bundle(bundle) => {
                let messages = bundle
                    .messages
                    .iter()
                    .filter_map(|inner| self.admit_message(session, inner))
                    .map(Cow::into_owned)
                    .collect();
                Some(Cow::Owned(Message::Bundle(BundleMessage {
                    timestamp: bundle.timestamp,
                    messages,
                })))
            }
            _ => Some(Cow::Borrowed(message)),
        }
    }

    /// Send `message` to `session`, as much of it as the session may see,
    /// waiting for room in its queue.
    pub(crate) async fn reply(
        &self,
        session: &Session,
        message: &Message,
    ) -> Result<(), TransportError> {
        let Some(message) = self.admit_message(session, message) else {
            return Ok(());
        };
        match codec::encode(&message) {
            Ok(bytes) => raw::send(session, bytes).await,
            Err(e) => {
                warn!("Failed to encode a reply to {}: {}", session.id, e);
                Ok(())
            }
        }
    }

    /// The part of `params` that `session` may see, rewritten where the
    /// policy says so.
    pub(crate) fn admit_params(
        &self,
        session: &Session,
        params: Vec<ParamValue>,
    ) -> Vec<ParamValue> {
        self.policy.admit_params(session, params)
    }

    /// Send `session` the part of `params` it may see as SNAPSHOT frames of
    /// at most [`MAX_SNAPSHOT_CHUNK_SIZE`] params each. With nothing left,
    /// one empty SNAPSHOT is sent if `send_empty`, else nothing.
    pub(crate) async fn send_snapshot(
        &self,
        session: &Session,
        params: Vec<ParamValue>,
        send_empty: bool,
    ) {
        let params = self.policy.admit_params(session, params);
        if params.is_empty() && !send_empty {
            return;
        }
        if params.len() <= MAX_SNAPSHOT_CHUNK_SIZE {
            let count = params.len();
            match codec::encode(&Message::Snapshot(SnapshotMessage { params })) {
                Ok(bytes) => {
                    let _ = raw::send(session, bytes).await;
                }
                Err(e) => warn!("Failed to encode snapshot ({} params): {}", count, e),
            }
            return;
        }
        let chunk_count = params.len().div_ceil(MAX_SNAPSHOT_CHUNK_SIZE);
        debug!(
            "Chunking snapshot of {} params into {} chunks",
            params.len(),
            chunk_count
        );
        for (i, chunk) in params.chunks(MAX_SNAPSHOT_CHUNK_SIZE).enumerate() {
            let msg = Message::Snapshot(SnapshotMessage {
                params: chunk.to_vec(),
            });
            match codec::encode(&msg) {
                Ok(bytes) => {
                    if let Err(e) = raw::send(session, bytes).await {
                        warn!(
                            "Failed to send snapshot chunk {}/{}: {}",
                            i + 1,
                            chunk_count,
                            e
                        );
                        break;
                    }
                }
                Err(e) => warn!(
                    "Failed to encode snapshot chunk {}/{}: {}",
                    i + 1,
                    chunk_count,
                    e
                ),
            }
        }
    }

    /// The part of `params` an MQTT client may be sent as retained
    /// messages. The adapter writes them to its socket itself, so the
    /// oracle checks them here, on their way out.
    #[cfg(feature = "mqtt-server")]
    pub(crate) fn retained_for(
        &self,
        session: &Session,
        params: Vec<ParamValue>,
    ) -> Vec<ParamValue> {
        let params = self.policy.admit_params(session, params);
        #[cfg(any(test, feature = "egress-oracle"))]
        super::oracle::enforce(
            &Message::Snapshot(SnapshotMessage {
                params: params.clone(),
            }),
            session,
            &self.policy,
        );
        params
    }
}

/// Send an ERROR on a connection that has no session yet (a refused
/// HELLO).
pub(crate) async fn error_before_session(outbox: &Outbox, error: ErrorMessage) {
    if let Ok(bytes) = codec::encode(&Message::Error(error)) {
        let _ = outbox.send(bytes).await;
    }
}

/// Send `session` an ERROR without waiting for room (a notice right
/// before the router closes it).
pub(crate) fn error_now(session: &Session, error: ErrorMessage) {
    if let Ok(bytes) = codec::encode(&Message::Error(error)) {
        let _ = raw::try_send(session, bytes);
    }
}
