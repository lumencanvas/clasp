//! Snapshots that cannot leave a subscriber on an older value.
//!
//! A snapshot for a session that is already subscribed races with writes:
//! the snapshot is read, a write lands and is queued for the subscriber,
//! then the snapshot, holding the older value, is queued behind it. A
//! client applies a snapshot as it comes, so it would end on the older
//! value. Settling after the snapshot is queued sends each value a write
//! moved on since the read, behind the snapshot.

use clasp_core::{codec, Message, ParamValue, SetMessage, SignalType};
use std::sync::Arc;

use super::fanout::{Frames, Judge};
use super::{raw, Deliverer};
use crate::session::Session;

impl Deliverer {
    /// Send `params` as SNAPSHOT frames to `session`, which is subscribed
    /// to them, then settle them (see the module docs).
    pub(crate) async fn send_live_snapshot(
        &self,
        session: &Arc<Session>,
        params: Vec<ParamValue>,
        send_empty: bool,
    ) {
        let read: Vec<(String, u64)> = params
            .iter()
            .map(|param| (param.address.clone(), param.revision))
            .collect();
        self.send_snapshot(session, params, send_empty).await;
        self.settle(session, &read);
    }

    /// Queue for `session` the current value of each address in `read`
    /// that a write moved past the revision it was read at. Under the
    /// address's write order, so no write to it is queued in between.
    fn settle(&self, session: &Arc<Session>, read: &[(String, u64)]) {
        let state = self.policy.state();
        for (address, revision) in read {
            let moved = |state: &crate::state::RouterState| {
                state
                    .get_state(address)
                    .filter(|now| now.revision > *revision)
            };
            if moved(state).is_none() {
                continue;
            }
            let _order = state.write_order(address);
            let Some(now) = moved(state) else {
                continue;
            };
            let message = Message::Set(SetMessage {
                address: address.clone(),
                value: now.value,
                revision: Some(now.revision),
                lock: false,
                unlock: false,
                ttl: None,
            });
            let Ok(frame) = codec::encode(&message) else {
                continue;
            };
            let admit = Judge::new(&self.policy, address).admit(session, &message);
            if let Some(bytes) = Frames::new(Some(&message), frame).get(admit) {
                let key = Some(Arc::from(address.as_str()));
                raw::queue_tracked(session, bytes, SignalType::Param, key);
            }
        }
    }
}

#[cfg(test)]
#[path = "settle_tests.rs"]
mod tests;
