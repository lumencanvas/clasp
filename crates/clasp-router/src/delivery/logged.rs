//! Events on logged addresses: live delivery as LOGGED or plain PUBLISH,
//! the shared (cluster) log, and the catch-up of a resumable subscription.

use bytes::Bytes;
use clasp_core::{codec, LoggedMessage, Message, PublishMessage};
use std::sync::Arc;
use tracing::warn;

use super::fanout::{Frames, Judge};
use super::policy::{may_read, Admit};
use super::{raw, Deliverer};
use crate::event_log::{EventLog, LoggedEvent, MAX_PENDING_DURING_CATCH_UP};
use crate::session::{Session, SessionId};

/// What became of a PUBLISH handed to [`Deliverer::publish`].
pub(crate) enum Published {
    /// Delivered on this pod; the caller forwards it to other pods.
    Local,
    /// Appended to the shared log, from which every pod, this one too,
    /// delivers it. The caller must not also forward it.
    #[cfg_attr(not(feature = "nats"), allow(dead_code))]
    Shared,
    /// The shared log refused it, so nobody got it. The caller tells the
    /// author and does not forward it.
    #[cfg_attr(not(feature = "nats"), allow(dead_code))]
    LogUnavailable,
}

/// The decoded forms of one logged event, when the policy may rewrite it.
struct Decoded {
    plain: Message,
    logged: Message,
}

impl Decoded {
    fn new(event: &LoggedEvent, publish: Option<&PublishMessage>) -> Option<Self> {
        let publish = match publish {
            Some(publish) => publish.clone(),
            None => match codec::decode(&event.frame) {
                Ok((Message::Logged(logged), _)) => logged.publish,
                _ => return None,
            },
        };
        Some(Self {
            plain: Message::Publish(publish.clone()),
            logged: Message::Logged(LoggedMessage {
                seq: event.seq,
                publish,
            }),
        })
    }
}

impl Deliverer {
    /// Deliver a PUBLISH from `author` to this pod's subscribers.
    ///
    /// An Event on an address the event log covers is appended to the log
    /// first. Sessions with a resumable subscription for it get the LOGGED
    /// frame; the others get `frame`, the plain PUBLISH. Everything else
    /// goes out as an ordinary fan-out.
    pub(crate) async fn publish(
        &self,
        event_log: Option<&Arc<EventLog>>,
        pub_msg: &PublishMessage,
        message: &Message,
        frame: &Bytes,
        author: &SessionId,
    ) -> Published {
        let signal = pub_msg.signal;
        let log = event_log
            .filter(|log| log.logs(&pub_msg.address, signal))
            .filter(|_| crate::event_log::fits_in_log(pub_msg, frame));

        #[cfg(feature = "nats")]
        if let Some(shared) = log.and_then(|log| log.as_shared()) {
            return match shared.append(pub_msg, frame.clone(), author).await {
                Ok(_) => Published::Shared,
                Err(e) => {
                    warn!(
                        "Could not append the event on {} to the event log: {}",
                        pub_msg.address, e
                    );
                    Published::LogUnavailable
                }
            };
        }

        let subscribers = self
            .subscriptions
            .find_subscribers(&pub_msg.address, signal);

        #[cfg(feature = "metrics")]
        metrics::histogram!("clasp_broadcast_fanout").record(subscribers.len() as f64);

        if let Some(memory) = log.and_then(|log| log.memory()) {
            let appended = memory.append(pub_msg, author, |event| {
                let recipients = self.sessions_for(&subscribers, author);
                self.deliver_event(event, Some(pub_msg), frame, &recipients);
            });
            match appended {
                Ok(()) => return Published::Local,
                Err(e) => warn!(
                    "Could not log the event on {}, delivering it unlogged: {}",
                    pub_msg.address, e
                ),
            }
        }

        self.fanout(message, frame, &subscribers, Some(author));
        Published::Local
    }

    /// Deliver an event this pod's consumer read from the shared event log
    /// to the pod's subscribers, except the session that published it.
    #[cfg(feature = "nats")]
    pub(crate) fn deliver_shared(
        &self,
        shared: &crate::event_log::SharedLog,
        entry: &clasp_bus::LogEntry,
    ) {
        shared.deliver(entry, |event, publish| {
            let subscribers = self
                .subscriptions
                .find_subscribers(&publish.address, publish.signal);
            let recipients = self.sessions_for(&subscribers, &event.author);
            self.deliver_event(event, Some(publish), &entry.payload, &recipients);
        });
    }

    /// Hand one logged event to one session that subscribes to its address.
    /// `plain` is the event's PUBLISH frame.
    #[cfg(test)]
    pub(crate) fn deliver_logged(
        &self,
        session: &Arc<Session>,
        event: &LoggedEvent,
        plain: &Bytes,
    ) {
        self.deliver_event(event, None, plain, std::slice::from_ref(session));
    }

    fn sessions_for(&self, ids: &[SessionId], author: &SessionId) -> Vec<Arc<Session>> {
        ids.iter()
            .filter(|id| *id != author)
            .filter_map(|id| self.sessions.get(id).map(|e| Arc::clone(e.value())))
            .collect()
    }

    /// Hand one logged event to each of `recipients`, as much of it as each
    /// may see.
    ///
    /// A session without a resumable subscription for it gets the plain
    /// PUBLISH through the usual drop-tracking path. A session that is
    /// catching up holds the event until its replay is sent (and admitted
    /// again then). Otherwise the LOGGED frame is queued; if the queue is
    /// full the session is disconnected rather than missing a logged event,
    /// and it resumes from its cursor when it reconnects.
    fn deliver_event(
        &self,
        event: &LoggedEvent,
        publish: Option<&PublishMessage>,
        plain: &Bytes,
        recipients: &[Arc<Session>],
    ) {
        let mut judge = Judge::new(&self.policy, &event.address);
        if judge.hidden() || recipients.is_empty() {
            return;
        }
        let decoded = if judge.public() {
            None
        } else {
            match Decoded::new(event, publish) {
                Some(decoded) => Some(decoded),
                None => return,
            }
        };
        let mut plain_frames = Frames::new(decoded.as_ref().map(|d| &d.plain), plain.clone());
        let mut logged_frames =
            Frames::new(decoded.as_ref().map(|d| &d.logged), event.frame.clone());
        for session in recipients {
            let admit = match &decoded {
                Some(decoded) => judge.admit(session, &decoded.plain),
                None if may_read(session, &event.address) => Admit::AsIs,
                None => Admit::Deny,
            };
            if admit == Admit::Deny {
                continue;
            }
            let mut state = session.resume_state();
            if !state.wants(event) {
                drop(state);
                if let Some(frame) = plain_frames.get(admit) {
                    let queued = raw::queue_tracked(session, frame, event.signal, None);
                    crate::telemetry::delivered("logged", usize::from(queued));
                }
                continue;
            }
            if let Some(pending) = state.pending.as_mut() {
                if pending.len() >= MAX_PENDING_DURING_CATCH_UP {
                    state.overflowed = true;
                } else {
                    pending.push(event.clone());
                }
                continue;
            }
            drop(state);
            if let Some(frame) = logged_frames.get(admit) {
                if raw::queue_logged(session, frame) {
                    crate::telemetry::delivered("logged", 1);
                } else {
                    raw::disconnect_lagging(session);
                }
            }
        }
    }

    /// Send one event of a catch-up to `session`, waiting for room, if the
    /// session may see it. Err if the connection is gone.
    pub(crate) async fn send_logged(
        &self,
        session: &Session,
        event: &LoggedEvent,
    ) -> Result<(), ()> {
        let mut judge = Judge::new(&self.policy, &event.address);
        if judge.hidden() {
            return Ok(());
        }
        let frame = if judge.public() {
            if !may_read(session, &event.address) {
                return Ok(());
            }
            event.frame.clone()
        } else {
            let Some(decoded) = Decoded::new(event, None) else {
                return Ok(());
            };
            let admit = judge.admit(session, &decoded.logged);
            match Frames::new(Some(&decoded.logged), event.frame.clone()).get(admit) {
                Some(frame) => frame,
                None => return Ok(()),
            }
        };
        raw::send(session, frame).await.map_err(|_| ())?;
        crate::telemetry::delivered("logged", 1);
        Ok(())
    }
}
