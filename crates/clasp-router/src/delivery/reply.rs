//! Frames for one session: replies to its requests, snapshots, notices.

use bytes::Bytes;
use clasp_core::{codec, BundleMessage, ErrorMessage, Message, ParamValue, SnapshotMessage};
use clasp_transport::TransportError;
use std::borrow::Cow;
use tracing::{debug, warn};

use super::fanout::{describe, Judge};
use super::policy::Admit;
use super::{raw, Deliverer, Outbox};
use crate::refusals::{Refusal, RefusedHello};
use crate::session::Session;

/// Bytes of params, as [`param_bytes`] estimates them, gathered into one
/// SNAPSHOT frame. Well under the frame payload limit (65,535 bytes), so
/// the estimate's error rarely matters; a frame that still comes out too
/// large is split.
const SNAPSHOT_FRAME_BYTES: usize = 32 * 1024;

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
                correlation_id: snapshot.correlation_id,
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
        if let Message::Error(error) = &*message {
            self.refusals.count(error.code, &error.message);
            session.refused.note(Refusal::of(error));
        }
        match codec::encode(&message) {
            Ok(bytes) => {
                raw::send(session, bytes).await?;
                crate::telemetry::delivered("reply", 1);
                Ok(())
            }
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

    /// Send `session` the part of `params` it may see as SNAPSHOT frames,
    /// each within the frame payload limit. With nothing left, one empty
    /// SNAPSHOT is sent if `send_empty`, else nothing.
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
        let frames = snapshot_frames(params);
        if frames.len() > 1 {
            debug!("Sending snapshot as {} frames", frames.len());
        }
        let count = frames.len();
        for (i, bytes) in frames.into_iter().enumerate() {
            if let Err(e) = raw::send(session, bytes).await {
                warn!("Failed to send snapshot frame {}/{}: {}", i + 1, count, e);
                break;
            }
            crate::telemetry::delivered("snapshot", 1);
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
                correlation_id: None,
            }),
            session,
            &self.policy,
        );
        params
    }
}

/// Send an ERROR on a connection that has no session yet (a refused
/// HELLO).
async fn error_before_session(outbox: &Outbox, error: ErrorMessage) {
    if let Ok(bytes) = codec::encode(&Message::Error(error)) {
        let _ = outbox.send(bytes).await;
    }
}

impl Deliverer {
    /// Refuse the HELLO of the client that calls itself `name`: count it
    /// and keep it for the console (see [`crate::refusals`]), then send
    /// the ERROR.
    pub(crate) async fn refuse_hello(&self, outbox: &Outbox, name: &str, error: ErrorMessage) {
        self.refusals.hello(RefusedHello {
            name: name.to_string(),
            peer: outbox.peer(),
            refusal: Refusal::of(&error),
        });
        error_before_session(outbox, error).await;
    }
}

/// Send `session` an ERROR without waiting for room (a notice right
/// before the router closes it).
pub(crate) fn error_now(session: &Session, error: ErrorMessage) {
    if let Ok(bytes) = codec::encode(&Message::Error(error)) {
        let _ = raw::try_send(session, bytes);
    }
}

/// `params` as encoded SNAPSHOT frames, each within the frame payload
/// limit. An empty list is one empty SNAPSHOT. A param too large for a
/// frame of its own is left out, with a warning.
fn snapshot_frames(params: Vec<ParamValue>) -> Vec<Bytes> {
    let mut frames = Vec::new();
    if params.is_empty() {
        encode_split(params, &mut frames);
        return frames;
    }
    let mut chunk = Vec::new();
    let mut size = 0;
    for param in params {
        let bytes = param_bytes(&param);
        if !chunk.is_empty() && size + bytes > SNAPSHOT_FRAME_BYTES {
            encode_split(std::mem::take(&mut chunk), &mut frames);
            size = 0;
        }
        size += bytes;
        chunk.push(param);
    }
    encode_split(chunk, &mut frames);
    frames
}

/// Encode `params` as one SNAPSHOT, or, if that is too large for a frame,
/// as two halves, and so on.
fn encode_split(params: Vec<ParamValue>, frames: &mut Vec<Bytes>) {
    let message = Message::Snapshot(SnapshotMessage {
        params,
        correlation_id: None,
    });
    match codec::encode(&message) {
        Ok(bytes) => frames.push(bytes),
        Err(e) => {
            let Message::Snapshot(SnapshotMessage { mut params, .. }) = message else {
                unreachable!("built as a SNAPSHOT above");
            };
            match (e, params.len()) {
                (clasp_core::Error::PayloadTooLarge(_), 2..) => {
                    let tail = params.split_off(params.len() / 2);
                    encode_split(params, frames);
                    encode_split(tail, frames);
                }
                (e, _) => {
                    let first = params.first().map_or("", |p| p.address.as_str());
                    warn!(
                        "Snapshot param(s) from {} left out, cannot be encoded: {}",
                        first, e
                    );
                }
            }
        }
    }
}

/// Roughly the encoded size of `param`.
fn param_bytes(param: &ParamValue) -> usize {
    32 + param.address.len()
        + param.writer.as_ref().map_or(0, String::len)
        + param.value.approx_bytes()
}
