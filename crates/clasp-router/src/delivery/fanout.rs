//! One SET or PUBLISH to many sessions.
//!
//! The policy classifies the address once per message. In the common case,
//! `Public`, every recipient that may read the address gets the same encoded
//! frame and the filter is never called. `Hidden` sends nothing. `Redacted`
//! asks the filter once and shares its answer. `PerRecipient` asks for each
//! recipient, and each distinct rewrite is encoded once.

use bytes::Bytes;
use clasp_core::{codec, Message, SignalType};
use std::sync::Arc;
use tracing::warn;

use super::policy::{may_read, Admit, Policy, Rewrite, Visibility};
use super::{raw, Deliverer};
use crate::session::{Session, SessionId};

/// Above this many recipients the sends run on a spawned task, off the
/// caller's path.
const CONCURRENT_BROADCAST_THRESHOLD: usize = 10;

/// Decides what each recipient of one message gets.
pub(super) struct Judge<'p> {
    policy: &'p Policy,
    class: Visibility,
    /// With `Redacted`: the answer for every session that may read the
    /// address, once the first one has been asked about.
    shared: Option<Admit>,
}

impl<'p> Judge<'p> {
    pub(super) fn new(policy: &'p Policy, address: &str) -> Self {
        Self {
            policy,
            class: policy.classify(address),
            shared: None,
        }
    }

    pub(super) fn hidden(&self) -> bool {
        self.class == Visibility::Hidden
    }

    pub(super) fn public(&self) -> bool {
        self.class == Visibility::Public
    }

    /// What `session` gets of `message`, a SET, PUBLISH or LOGGED.
    pub(super) fn admit(&mut self, session: &Session, message: &Message) -> Admit {
        if self.class != Visibility::Redacted {
            return self.policy.admit(session, message, self.class);
        }
        let Some((address, _, _)) = describe(message) else {
            return Admit::AsIs;
        };
        if !may_read(session, address) {
            return Admit::Deny;
        }
        if let Some(shared) = &self.shared {
            return shared.clone();
        }
        let answer = self.policy.admit(session, message, self.class);
        self.shared = Some(answer.clone());
        answer
    }
}

/// The frames of one message, encoded once per distinct rewrite.
pub(super) struct Frames<'m> {
    /// The message, to rewrite. `None` when the caller knows no rewrite can
    /// come (a `Public` address) and did not decode it.
    source: Option<&'m Message>,
    frame: Bytes,
    rewrites: Vec<(Rewrite, Bytes)>,
}

impl<'m> Frames<'m> {
    pub(super) fn new(source: Option<&'m Message>, frame: Bytes) -> Self {
        Self {
            source,
            frame,
            rewrites: Vec::new(),
        }
    }

    /// The frame for a recipient the policy answered `admit` for.
    pub(super) fn get(&mut self, admit: Admit) -> Option<Bytes> {
        match admit {
            Admit::Deny => None,
            Admit::AsIs => Some(self.frame.clone()),
            Admit::Rewrite(rewrite) => {
                if let Some((_, frame)) = self.rewrites.iter().find(|(r, _)| *r == rewrite) {
                    return Some(frame.clone());
                }
                let Some(source) = self.source else {
                    // A rewrite needs the message; without it nothing is
                    // sent rather than the unrewritten frame.
                    warn!("A rewrite for a frame that was not decoded; not sent");
                    return None;
                };
                match codec::encode(&rewrite.apply(source)) {
                    Ok(frame) => {
                        self.rewrites.push((rewrite, frame.clone()));
                        Some(frame)
                    }
                    Err(e) => {
                        warn!("Could not encode a rewritten frame: {}", e);
                        None
                    }
                }
            }
        }
    }
}

/// Address, signal type and coalesce key of a SET, PUBLISH or LOGGED: a
/// SET is a Param coalesced by its address, a PUBLISH has the signal type
/// it declares (Event if none) and is never coalesced.
pub(super) fn describe(message: &Message) -> Option<(&str, SignalType, Option<Arc<str>>)> {
    match message {
        Message::Set(set) => Some((
            set.address.as_str(),
            SignalType::Param,
            Some(Arc::from(set.address.as_str())),
        )),
        Message::Publish(publish) => Some((
            publish.address.as_str(),
            publish.signal.unwrap_or(SignalType::Event),
            None,
        )),
        Message::Logged(logged) => Some((
            logged.publish.address.as_str(),
            logged.publish.signal.unwrap_or(SignalType::Event),
            None,
        )),
        _ => None,
    }
}

impl Deliverer {
    /// Send `frame`, the encoding of `message` (a SET or PUBLISH), to the
    /// sessions in `subscribers` except `exclude`, each getting what the
    /// policy lets it see.
    ///
    /// Pass `Some(author)` to skip the sender (a PUBLISH), or `None` to
    /// reach every subscriber (a SET, whose writer also gets the update
    /// through its own subscription).
    pub(crate) fn fanout(
        &self,
        message: &Message,
        frame: &Bytes,
        subscribers: &[SessionId],
        exclude: Option<&SessionId>,
    ) {
        let Some((address, _, _)) = describe(message) else {
            return;
        };
        if self.policy.classify(address) == Visibility::Hidden || subscribers.is_empty() {
            return;
        }
        // Collect handles in one pass over the session map, then release
        // its locks before sending.
        let targets: Vec<Arc<Session>> = subscribers
            .iter()
            .filter(|id| exclude != Some(*id))
            .filter_map(|id| self.sessions.get(id).map(|entry| Arc::clone(entry.value())))
            .collect();
        if targets.is_empty() {
            return;
        }
        if targets.len() > CONCURRENT_BROADCAST_THRESHOLD {
            let policy = self.policy.clone();
            let message = message.clone();
            let frame = frame.clone();
            tokio::spawn(async move { send_each(&policy, &message, &frame, &targets) });
        } else {
            send_each(&self.policy, message, frame, &targets);
        }
    }
}

fn send_each(policy: &Policy, message: &Message, frame: &Bytes, targets: &[Arc<Session>]) {
    let Some((address, signal, key)) = describe(message) else {
        return;
    };
    let mut judge = Judge::new(policy, address);
    let mut frames = Frames::new(Some(message), frame.clone());
    for session in targets {
        if let Some(bytes) = frames.get(judge.admit(session, message)) {
            raw::queue_tracked(session, bytes, signal, key.clone());
        }
    }
}
