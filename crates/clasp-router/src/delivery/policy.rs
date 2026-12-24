//! What one session may be sent.
//!
//! Two rules decide it for every frame the router sends, live or not:
//!
//! 1. The session's token holds a read or admin scope for the address
//!    ([`Session::has_strict_read_scope`]); a write scope alone does not
//!    let a client read. A session without a token in open mode passes.
//!    The one exception is a P2P signal addressed to the session itself.
//! 2. The application's [`SnapshotFilter`], when one is installed, leaves
//!    the value visible. A value it rewrites (a redacted field) is sent
//!    rewritten.
//!
//! [`Policy`] applies both. The egress oracle checks every outbound frame
//! against the same two rules, so the router cannot drift from them.

use clasp_core::{Message, ParamValue, PublishMessage, Value};
use std::sync::Arc;

use crate::{session::Session, state::RouterState};

/// Application-specific visibility and redaction.
///
/// The router applies it to every value it sends a session: the SNAPSHOT
/// after WELCOME, SUBSCRIBE snapshots, GET, every live SET and PUBLISH (and
/// their LOGGED form), replay and catch-up, rule actions, values from other
/// pods, MQTT retained values and federation sync. It is the
/// application's half of what a session may see; token scopes are the
/// other half and are checked before it.
pub trait SnapshotFilter: Send + Sync {
    /// Filter values before delivery to a session.
    ///
    /// - `params`: the values about to be sent
    /// - `session`: the session receiving them
    /// - `state`: the current router state
    ///
    /// Returns what the session may see: a value left out is not sent, a
    /// value changed (a field removed) is sent changed. It must not add
    /// values or change addresses. For a PUBLISH the router passes its
    /// `value` and `payload` here one at a time, under its address.
    fn filter_snapshot(
        &self,
        params: Vec<ParamValue>,
        session: &Session,
        state: &RouterState,
    ) -> Vec<ParamValue>;

    /// How every delivery of `address` is treated, decided once per message
    /// so a fan-out does no per-recipient work in the common case.
    ///
    /// The default, [`Visibility::PerRecipient`], is always correct: the
    /// router then calls [`filter_snapshot`](Self::filter_snapshot) for
    /// each recipient. Return a narrower answer to make fan-out cheaper.
    fn classify(&self, _address: &str) -> Visibility {
        Visibility::PerRecipient
    }
}

/// How a [`SnapshotFilter`] treats an address for every recipient.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// Every session sees values here as written: the encoded frame is
    /// shared and the filter is not called.
    Public,
    /// No session sees anything here.
    Hidden,
    /// Every session sees the same rewritten value: the filter's answer
    /// here does not depend on the recipient, so it runs once per message.
    Redacted,
    /// The answer depends on the recipient (owner or state rules): the
    /// filter runs for each one.
    PerRecipient,
}

/// What a session gets of one signal.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Admit {
    /// Nothing.
    Deny,
    /// The frame as it is.
    AsIs,
    /// The frame with these fields replaced.
    Rewrite(Rewrite),
}

/// Replacement value fields for a SET or PUBLISH the policy rewrote.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rewrite {
    /// A SET's value or a PUBLISH's `value`.
    pub value: Option<Value>,
    /// A PUBLISH's `payload`.
    pub payload: Option<Value>,
}

impl Rewrite {
    /// `message` with the rewritten fields. Only a SET, PUBLISH or LOGGED
    /// is ever rewritten; anything else comes back unchanged.
    pub(crate) fn apply(&self, message: &Message) -> Message {
        match message {
            Message::Set(set) => {
                let mut set = set.clone();
                if let Some(value) = &self.value {
                    set.value = value.clone();
                }
                Message::Set(set)
            }
            Message::Publish(publish) => Message::Publish(self.apply_publish(publish)),
            Message::Logged(logged) => Message::Logged(clasp_core::LoggedMessage {
                seq: logged.seq,
                publish: self.apply_publish(&logged.publish),
            }),
            other => other.clone(),
        }
    }

    pub(crate) fn apply_publish(&self, publish: &PublishMessage) -> PublishMessage {
        let mut publish = publish.clone();
        if self.value.is_some() {
            publish.value = self.value.clone();
        }
        if self.payload.is_some() {
            publish.payload = self.payload.clone();
        }
        publish
    }
}

/// Whether `session`'s token lets it read `address` (rule 1 above).
pub(crate) fn may_read(session: &Session, address: &str) -> bool {
    session.has_strict_read_scope(address) || is_own_signal(session, address)
}

/// A P2P signal addressed to `session`. It was sent by a client allowed to
/// write it, to this session alone, so no read scope is asked for.
fn is_own_signal(session: &Session, address: &str) -> bool {
    address
        .strip_prefix(clasp_core::P2P_SIGNAL_PREFIX)
        .is_some_and(|target| target == session.id)
}

/// The application filter, if any, and the state it may consult.
#[derive(Clone)]
pub(crate) struct Policy {
    filter: Option<Arc<dyn SnapshotFilter>>,
    state: Arc<RouterState>,
}

impl Policy {
    pub(crate) fn new(filter: Option<Arc<dyn SnapshotFilter>>, state: Arc<RouterState>) -> Self {
        Self { filter, state }
    }

    #[cfg(any(test, feature = "egress-oracle"))]
    pub(crate) fn filter(&self) -> Option<&dyn SnapshotFilter> {
        self.filter.as_deref()
    }

    pub(crate) fn state(&self) -> &Arc<RouterState> {
        &self.state
    }

    /// The filter's answer for `address`, the same for every recipient.
    pub(crate) fn classify(&self, address: &str) -> Visibility {
        match &self.filter {
            None => Visibility::Public,
            Some(filter) => filter.classify(address),
        }
    }

    /// What `session` gets of a value at `address`. `class` is
    /// [`classify`](Self::classify) for the address.
    fn admit_value(
        &self,
        session: &Session,
        address: &str,
        value: &Value,
        class: Visibility,
    ) -> Option<Option<Value>> {
        match class {
            Visibility::Public => Some(None),
            Visibility::Hidden => None,
            Visibility::Redacted | Visibility::PerRecipient => {
                let filter = self.filter.as_ref()?;
                let param = ParamValue {
                    address: address.to_string(),
                    value: value.clone(),
                    revision: 0,
                    writer: None,
                    timestamp: None,
                };
                let kept = filter
                    .filter_snapshot(vec![param], session, &self.state)
                    .pop()?;
                if kept.address != address {
                    return None;
                }
                if kept.value == *value {
                    Some(None)
                } else {
                    Some(Some(kept.value))
                }
            }
        }
    }

    /// What `session` gets of a SET, PUBLISH or LOGGED `message`, given the
    /// class of its address. Any other message is `AsIs`.
    pub(crate) fn admit(&self, session: &Session, message: &Message, class: Visibility) -> Admit {
        let (address, value, payload) = match message {
            Message::Set(set) => (set.address.as_str(), Some(&set.value), None),
            Message::Publish(publish) => fields(publish),
            Message::Logged(logged) => fields(&logged.publish),
            _ => return Admit::AsIs,
        };
        if !may_read(session, address) || class == Visibility::Hidden {
            return Admit::Deny;
        }
        if class == Visibility::Public {
            return Admit::AsIs;
        }
        // Visibility is decided by address, so a PUBLISH without a value is
        // still asked about, as a null; a rewrite of that null is ignored.
        let probe = value.unwrap_or(&Value::Null);
        let Some(rewritten) = self.admit_value(session, address, probe, class) else {
            return Admit::Deny;
        };
        let value = rewritten.filter(|_| value.is_some());
        let payload = match payload {
            None => None,
            Some(payload) => match self.admit_value(session, address, payload, class) {
                None => return Admit::Deny,
                Some(rewritten) => rewritten,
            },
        };
        if value.is_none() && payload.is_none() {
            Admit::AsIs
        } else {
            Admit::Rewrite(Rewrite { value, payload })
        }
    }

    /// The part of `params` that `session` may see, rewritten where the
    /// filter says so.
    pub(crate) fn admit_params(
        &self,
        session: &Session,
        mut params: Vec<ParamValue>,
    ) -> Vec<ParamValue> {
        params.retain(|param| may_read(session, &param.address));
        // A writer is a session id: show it only to that session, so no
        // client learns the ids of others.
        for param in &mut params {
            if param.writer.as_deref() != Some(session.id.as_str()) {
                param.writer = None;
            }
        }
        match &self.filter {
            Some(filter) if !params.is_empty() => {
                filter.filter_snapshot(params, session, &self.state)
            }
            _ => params,
        }
    }

    /// Whether `session` may learn that `address` exists (QUERY results,
    /// federation revision vectors): it may read it and the filter does
    /// not hide it.
    pub(crate) fn may_see(&self, session: &Session, address: &str) -> bool {
        if !may_read(session, address) {
            return false;
        }
        match self.classify(address) {
            Visibility::Public => true,
            Visibility::Hidden => false,
            class => self
                .admit_value(session, address, &Value::Null, class)
                .is_some(),
        }
    }
}

fn fields(publish: &PublishMessage) -> (&str, Option<&Value>, Option<&Value>) {
    (
        publish.address.as_str(),
        publish.value.as_ref(),
        publish.payload.as_ref(),
    )
}
