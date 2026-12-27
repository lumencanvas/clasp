//! Births in the same session, as srad-app should take them.
//!
//! srad-app 0.4 keeps a node's metrics as they were when a birth comes with
//! the bdSeq of the last one and the node has not died since: it takes the
//! birth for a copy. But a node born again in its session, because a host
//! asked it to or because it has metrics to add, keeps its bdSeq, as the
//! specification says. Its new metrics would never be seen, and a host
//! that asks for a rebirth because DATA names a metric it does not know
//! would ask again every few seconds, for good.
//!
//! So srad-app is handed such a birth with another bdSeq, which it takes
//! as a new session and reads whole, and the node's death later with that
//! same bdSeq, so the two still match. Nothing goes offline on the way.

use async_trait::async_trait;
use srad_client::{Event, EventLoop, LastWill, MessageKind, MessagePayload, NodeMessage};
use srad_types::payload::{metric, Message as _, Payload};
use std::collections::HashMap;

/// A node's session as the node gave it and as srad-app was told it.
struct Session {
    /// The bdSeq in the node's births.
    real: u64,
    /// The bdSeq srad-app has.
    given: u64,
    /// The time of the last birth srad-app took.
    born: u64,
}

/// The host's event loop, with births that repeat a node's session given
/// a bdSeq of their own.
pub(super) struct Rebirths<E> {
    inner: E,
    sessions: HashMap<(String, String), Session>,
}

impl<E> Rebirths<E> {
    pub fn new(inner: E) -> Rebirths<E> {
        Rebirths {
            inner,
            sessions: HashMap::new(),
        }
    }

    fn sort(&mut self, mut node: NodeMessage) -> NodeMessage {
        let key = (node.group_id.clone(), node.node_id.clone());
        match node.message.kind {
            MessageKind::Birth => {
                let Some(mut payload) = decoded(&mut node.message.payload) else {
                    return node;
                };
                if let (Some(real), Some(at)) = (bdseq(&payload), payload.timestamp) {
                    match self.sessions.get_mut(&key) {
                        Some(session) if session.real == real => {
                            // srad-app passes over a birth no later than the
                            // last one: leave that be.
                            if at > session.born && real <= 255 {
                                session.given = (session.given + 128) % 256;
                                session.born = at;
                                set_bdseq(&mut payload, session.given);
                            }
                        }
                        _ => {
                            let session = Session {
                                real,
                                given: real,
                                born: at,
                            };
                            self.sessions.insert(key, session);
                        }
                    }
                }
                node.message.payload = MessagePayload::Decoded(payload);
            }
            MessageKind::Death => {
                let Some(session) = self.sessions.remove(&key) else {
                    return node;
                };
                let Some(mut payload) = decoded(&mut node.message.payload) else {
                    return node;
                };
                if bdseq(&payload) == Some(session.real) {
                    set_bdseq(&mut payload, session.given);
                }
                node.message.payload = MessagePayload::Decoded(payload);
            }
            _ => {}
        }
        node
    }
}

#[async_trait]
impl<E: EventLoop + Send> EventLoop for Rebirths<E> {
    async fn poll(&mut self) -> Event {
        match self.inner.poll().await {
            Event::Node(node) => Event::Node(self.sort(node)),
            other => other,
        }
    }

    fn set_last_will(&mut self, will: LastWill) {
        self.inner.set_last_will(will);
    }
}

/// The payload, decoded; none when it does not decode (srad-app then
/// says why, from the bytes left in place).
fn decoded(payload: &mut MessagePayload) -> Option<Payload> {
    match payload {
        MessagePayload::Decoded(payload) => Some(std::mem::take(payload)),
        MessagePayload::Encoded(bytes) => Payload::decode(bytes.clone()).ok(),
    }
}

fn bdseq(payload: &Payload) -> Option<u64> {
    let metric = payload
        .metrics
        .iter()
        .find(|m| m.name.as_deref() == Some(srad_types::constants::BDSEQ))?;
    match metric.value {
        Some(metric::Value::LongValue(v)) => Some(v),
        Some(metric::Value::IntValue(v)) => Some(u64::from(v)),
        _ => None,
    }
}

fn set_bdseq(payload: &mut Payload, value: u64) {
    for metric in &mut payload.metrics {
        if metric.name.as_deref() == Some(srad_types::constants::BDSEQ) {
            metric.value = Some(match metric.value {
                Some(metric::Value::IntValue(_)) => metric::Value::IntValue(value as u32),
                _ => metric::Value::LongValue(value),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use srad_client::Message;
    use srad_types::payload::Metric;

    struct Script(Vec<Event>);

    #[async_trait]
    impl EventLoop for Script {
        async fn poll(&mut self) -> Event {
            self.0.remove(0)
        }
        fn set_last_will(&mut self, _: LastWill) {}
    }

    fn message(kind: MessageKind, bdseq: u64, at: u64) -> Event {
        let metric = Metric {
            name: Some("bdSeq".into()),
            value: Some(metric::Value::LongValue(bdseq)),
            ..Metric::default()
        };
        Event::Node(NodeMessage {
            group_id: "G".into(),
            node_id: "N".into(),
            message: Message {
                kind,
                payload: MessagePayload::Encoded(
                    Payload {
                        seq: Some(0),
                        timestamp: Some(at),
                        metrics: vec![metric],
                        ..Payload::default()
                    }
                    .encode_to_vec()
                    .into(),
                ),
            },
        })
    }

    /// What srad-app is handed: the kind and bdSeq.
    async fn next(events: &mut Rebirths<Script>) -> (MessageKind, Option<u64>) {
        let Event::Node(node) = events.poll().await else {
            panic!("not a node's");
        };
        let payload = node.message.payload.decode().unwrap();
        (node.message.kind, bdseq(&payload))
    }

    #[tokio::test]
    async fn a_birth_that_repeats_a_session_is_handed_over_as_a_new_one() {
        let mut events = Rebirths::new(Script(vec![
            message(MessageKind::Birth, 3, 100),
            message(MessageKind::Birth, 3, 100),
            message(MessageKind::Birth, 3, 200),
            message(MessageKind::Birth, 3, 300),
            message(MessageKind::Death, 3, 400),
            message(MessageKind::Birth, 4, 500),
            message(MessageKind::Death, 4, 600),
        ]));
        assert_eq!(next(&mut events).await, (MessageKind::Birth, Some(3)));
        assert_eq!(
            next(&mut events).await,
            (MessageKind::Birth, Some(3)),
            "no later than the last: srad-app passes over it"
        );
        assert_eq!(next(&mut events).await, (MessageKind::Birth, Some(131)));
        assert_eq!(next(&mut events).await, (MessageKind::Birth, Some(3)));
        assert_eq!(
            next(&mut events).await,
            (MessageKind::Death, Some(3)),
            "the death matches what srad-app was handed last"
        );
        assert_eq!(next(&mut events).await, (MessageKind::Birth, Some(4)));
        assert_eq!(next(&mut events).await, (MessageKind::Death, Some(4)));
    }
}
