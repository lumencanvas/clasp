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
//! So such a birth comes after a death of the node's own bdSeq, made here:
//! srad-app takes the node as dead, then born, and reads the birth whole.

use async_trait::async_trait;
use srad_client::{Event, EventLoop, LastWill, Message, MessageKind, MessagePayload, NodeMessage};
use srad_types::payload::{Message as _, Metric, Payload};
use std::collections::HashMap;

/// The host's event loop, with a death put before each birth that repeats
/// a node's session.
pub(super) struct Rebirths<E> {
    inner: E,
    /// The birth to hand over after the death made for it.
    waiting: Option<Event>,
    /// Each node's bdSeq and birth time, from its last birth; gone at its
    /// death.
    sessions: HashMap<(String, String), (u64, u64)>,
}

impl<E> Rebirths<E> {
    pub fn new(inner: E) -> Rebirths<E> {
        Rebirths {
            inner,
            waiting: None,
            sessions: HashMap::new(),
        }
    }

    fn sort(&mut self, node: NodeMessage) -> Event {
        let key = (node.group_id.clone(), node.node_id.clone());
        match node.message.kind {
            MessageKind::Death => {
                self.sessions.remove(&key);
            }
            MessageKind::Birth => {
                if let Some((bdseq, at)) = birth_of(&node.message.payload) {
                    let session = bdseq_value(&bdseq.value);
                    let again = match self.sessions.get(&key) {
                        // srad-app passes over a birth no later than the
                        // last one, so it gets no death either.
                        Some(&(last, born)) if last == session => {
                            if at <= born {
                                return Event::Node(node);
                            }
                            true
                        }
                        _ => false,
                    };
                    self.sessions.insert(key, (session, at));
                    if again {
                        let death = Event::Node(NodeMessage {
                            group_id: node.group_id.clone(),
                            node_id: node.node_id.clone(),
                            message: Message {
                                kind: MessageKind::Death,
                                payload: Payload {
                                    metrics: vec![bdseq],
                                    ..Payload::default()
                                }
                                .into(),
                            },
                        });
                        self.waiting = Some(Event::Node(node));
                        return death;
                    }
                }
            }
            _ => {}
        }
        Event::Node(node)
    }
}

#[async_trait]
impl<E: EventLoop + Send> EventLoop for Rebirths<E> {
    async fn poll(&mut self) -> Event {
        if let Some(event) = self.waiting.take() {
            return event;
        }
        match self.inner.poll().await {
            Event::Node(node) => self.sort(node),
            other => other,
        }
    }

    fn set_last_will(&mut self, will: LastWill) {
        self.inner.set_last_will(will);
    }
}

/// The bdSeq metric of a birth, and its time.
fn birth_of(payload: &MessagePayload) -> Option<(Metric, u64)> {
    let decoded;
    let payload = match payload {
        MessagePayload::Decoded(payload) => payload,
        MessagePayload::Encoded(bytes) => {
            decoded = Payload::decode(bytes.clone()).ok()?;
            &decoded
        }
    };
    let bdseq = payload
        .metrics
        .iter()
        .find(|m| m.name.as_deref() == Some(srad_types::constants::BDSEQ))
        .cloned()?;
    Some((bdseq, payload.timestamp?))
}

fn bdseq_value(value: &Option<srad_types::payload::metric::Value>) -> u64 {
    use srad_types::payload::metric::Value;
    match value {
        Some(Value::LongValue(v)) => *v,
        Some(Value::IntValue(v)) => u64::from(*v),
        _ => u64::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use srad_types::payload::metric::Value;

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
            value: Some(Value::LongValue(bdseq)),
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

    fn kind(event: &Event) -> &MessageKind {
        match event {
            Event::Node(node) => &node.message.kind,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_birth_that_repeats_a_session_comes_after_a_death() {
        let mut events = Rebirths::new(Script(vec![
            message(MessageKind::Birth, 3, 100),
            message(MessageKind::Birth, 3, 100),
            message(MessageKind::Birth, 3, 200),
            message(MessageKind::Death, 3, 300),
            message(MessageKind::Birth, 4, 400),
        ]));
        assert_eq!(kind(&events.poll().await), &MessageKind::Birth);
        assert_eq!(
            kind(&events.poll().await),
            &MessageKind::Birth,
            "no later than the last: srad-app passes over it, with no death"
        );
        assert_eq!(kind(&events.poll().await), &MessageKind::Death, "made");
        assert_eq!(kind(&events.poll().await), &MessageKind::Birth);
        assert_eq!(kind(&events.poll().await), &MessageKind::Death, "sent");
        assert_eq!(
            kind(&events.poll().await),
            &MessageKind::Birth,
            "a new session needs none"
        );
    }
}
