//! Clients that leave the leading `/` off addresses.
//!
//! A 4.x router took `a/b` in a SET, PUBLISH or GET, and the 3.x and 4.x
//! JavaScript clients match what they are sent against each pattern as
//! they spelled it. The router adds the slash to what such a client sends
//! (`clasp_core::limits::add_leading_slashes`), so its store, scopes and
//! subscriptions see one spelling, and records here, for that session
//! only, the subscriptions and GETs it made without one. Each frame to the
//! session is then given back the client's spelling: without the slash
//! where only a subscription or GET without one asked for it, as it is
//! where only a slashed one did or nothing matched, and in both spellings
//! where both did.
//!
//! A session that never sends an address without its slash has no record,
//! and its frames are not looked at.

use bytes::Bytes;
use clasp_core::address::Pattern;
use clasp_core::limits::lacks_leading_slash;
use clasp_core::{codec, Message};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

use crate::subscription::Subscription;

/// Subscriptions recorded per session, at most. The router refuses more
/// than `max_subscriptions_per_session` anyway; this bounds a client that
/// keeps sending refused ones.
const MAX_SUBSCRIPTIONS: usize = 4096;

/// GETs without the slash that wait for their reply, at most. Past this a
/// reply keeps the slash, and the client's GET times out as on a router
/// without this record.
const MAX_PENDING_GETS: usize = 256;

pub(crate) struct Slashless {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The session's subscriptions by id, each with whether it was sent
    /// without the slash. The patterns have it.
    subscriptions: HashMap<u32, (Pattern, bool)>,
    /// Subscriptions in `subscriptions` sent without the slash.
    bare_subscriptions: usize,
    /// For each address (with the slash) of a GET sent without one, how
    /// many such GETs wait for a reply.
    gets: HashMap<String, u32>,
    /// The sum of `gets`.
    pending_gets: usize,
}

/// The spellings an address goes out in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Forms {
    pub(super) bare: bool,
    pub(super) slashed: bool,
}

impl Forms {
    const AS_IS: Forms = Forms {
        bare: false,
        slashed: true,
    };
}

/// A frame for the session, in the spellings it asked for.
pub(super) enum Spelled {
    /// The frame as it was.
    AsIs(Bytes),
    /// The frame rewritten.
    One(Bytes),
    /// The address without its slash, then as it was.
    Both { bare: Bytes, slashed: Bytes },
}

impl Slashless {
    /// A record for a session that holds `existing`, the subscriptions it
    /// made before it first sent an address without the slash.
    pub(super) fn begin(existing: Vec<Subscription>) -> Self {
        let mut inner = Inner::default();
        for sub in existing.into_iter().take(MAX_SUBSCRIPTIONS) {
            inner.subscriptions.insert(sub.id, (sub.pattern, false));
        }
        Self {
            inner: Mutex::new(inner),
        }
    }

    /// Record a message the client sent, as it sent it.
    pub(super) fn inbound(&self, message: &Message) {
        self.inner.lock().inbound(message);
    }

    /// `data`, a frame for the session, in the spellings it asked for.
    pub(super) fn outbound(&self, data: Bytes) -> Spelled {
        let mut inner = self.inner.lock();
        if inner.bare_subscriptions == 0 && inner.pending_gets == 0 {
            return Spelled::AsIs(data);
        }
        let Ok((message, frame)) = codec::decode_without_limits(&data) else {
            return Spelled::AsIs(data);
        };
        let encode = |message: &Message| {
            codec::encode_with_options(message, Some(frame.flags.qos), frame.timestamp).ok()
        };
        let rewritten = match inner.spell(message) {
            Rewrite::AsIs(_) => None,
            Rewrite::One(message) => encode(&message).map(Spelled::One),
            Rewrite::Both(both) => match (encode(&both.0), encode(&both.1)) {
                (Some(bare), Some(slashed)) => Some(Spelled::Both { bare, slashed }),
                _ => None,
            },
        };
        rewritten.unwrap_or(Spelled::AsIs(data))
    }
}

/// What [`Inner::spell`] makes of a message.
pub(super) enum Rewrite {
    /// The message given back unchanged.
    AsIs(Message),
    /// The message rewritten.
    One(Message),
    /// The message without the slash, then as it was.
    Both(Box<(Message, Message)>),
}

impl Inner {
    fn inbound(&mut self, message: &Message) {
        match message {
            Message::Subscribe(sub) => {
                let bare = lacks_leading_slash(&sub.pattern);
                let slashed = if bare {
                    format!("/{}", sub.pattern)
                } else {
                    sub.pattern.clone()
                };
                let Ok(pattern) = Pattern::compile(&slashed) else {
                    return;
                };
                if self.subscriptions.len() >= MAX_SUBSCRIPTIONS
                    && !self.subscriptions.contains_key(&sub.id)
                {
                    return;
                }
                if let Some((_, was_bare)) = self.subscriptions.insert(sub.id, (pattern, bare)) {
                    self.bare_subscriptions -= usize::from(was_bare);
                }
                self.bare_subscriptions += usize::from(bare);
            }
            Message::Unsubscribe(unsub) => {
                if let Some((_, was_bare)) = self.subscriptions.remove(&unsub.id) {
                    self.bare_subscriptions -= usize::from(was_bare);
                }
            }
            Message::Get(get) if lacks_leading_slash(&get.address) => {
                if self.pending_gets < MAX_PENDING_GETS {
                    *self.gets.entry(format!("/{}", get.address)).or_default() += 1;
                    self.pending_gets += 1;
                }
            }
            Message::Bundle(bundle) => bundle.messages.iter().for_each(|m| self.inbound(m)),
            _ => {}
        }
    }

    /// The spellings `address` goes out in. With `reply`, a GET without the
    /// slash that waits for `address` asks for the bare one, and is
    /// answered.
    pub(super) fn forms(&mut self, address: &str, reply: bool) -> Forms {
        if address.len() < 2 || !address.starts_with('/') {
            return Forms::AS_IS;
        }
        let mut bare = false;
        let mut slashed = false;
        for (pattern, was_bare) in self.subscriptions.values() {
            let found = if *was_bare { &mut bare } else { &mut slashed };
            if !*found && pattern.matches(address) {
                *found = true;
            }
        }
        if reply {
            if let Some(waiting) = self.gets.get_mut(address) {
                bare = true;
                *waiting -= 1;
                self.pending_gets -= 1;
                if *waiting == 0 {
                    self.gets.remove(address);
                }
            }
        }
        Forms {
            bare,
            slashed: slashed || !bare,
        }
    }

    pub(super) fn spell(&mut self, message: Message) -> Rewrite {
        match message {
            Message::Set(_) | Message::Publish(_) | Message::Logged(_) => {
                let forms = match address_of(&message) {
                    Some(address) => self.forms(address, false),
                    None => Forms::AS_IS,
                };
                spelled(message, forms)
            }
            Message::Snapshot(mut snapshot) => {
                let mut changed = false;
                let mut params = Vec::with_capacity(snapshot.params.len());
                for param in snapshot.params {
                    let forms = self.forms(&param.address, true);
                    if forms.bare {
                        changed = true;
                        let mut bare = param.clone();
                        bare.address.remove(0);
                        params.push(bare);
                    }
                    if forms.slashed {
                        params.push(param);
                    }
                }
                snapshot.params = params;
                changed_if(changed, Message::Snapshot(snapshot))
            }
            Message::Bundle(mut bundle) => {
                let mut changed = false;
                let mut messages = Vec::with_capacity(bundle.messages.len());
                for message in bundle.messages {
                    match self.spell(message) {
                        Rewrite::AsIs(message) => messages.push(message),
                        Rewrite::One(message) => {
                            changed = true;
                            messages.push(message);
                        }
                        Rewrite::Both(both) => {
                            changed = true;
                            let (bare, slashed) = *both;
                            messages.push(bare);
                            messages.push(slashed);
                        }
                    }
                }
                bundle.messages = messages;
                changed_if(changed, Message::Bundle(bundle))
            }
            Message::Error(mut error) => {
                let bare = match error.address.as_deref() {
                    Some(address) => self.forms(address, true).bare,
                    None => false,
                };
                if bare {
                    if let Some(address) = error.address.as_mut() {
                        address.remove(0);
                    }
                }
                changed_if(bare, Message::Error(error))
            }
            Message::Ack(mut ack) => {
                let bare = match ack.address.as_deref() {
                    Some(address) => self.forms(address, false).bare,
                    None => false,
                };
                if bare {
                    if let Some(address) = ack.address.as_mut() {
                        address.remove(0);
                    }
                }
                changed_if(bare, Message::Ack(ack))
            }
            other => Rewrite::AsIs(other),
        }
    }
}

fn changed_if(changed: bool, message: Message) -> Rewrite {
    if changed {
        Rewrite::One(message)
    } else {
        Rewrite::AsIs(message)
    }
}

fn address_of(message: &Message) -> Option<&str> {
    match message {
        Message::Set(set) => Some(&set.address),
        Message::Publish(publish) => Some(&publish.address),
        Message::Logged(logged) => Some(&logged.publish.address),
        _ => None,
    }
}

fn address_mut(message: &mut Message) -> Option<&mut String> {
    match message {
        Message::Set(set) => Some(&mut set.address),
        Message::Publish(publish) => Some(&mut publish.address),
        Message::Logged(logged) => Some(&mut logged.publish.address),
        _ => None,
    }
}

fn spelled(message: Message, forms: Forms) -> Rewrite {
    match (forms.bare, forms.slashed) {
        (false, _) => Rewrite::AsIs(message),
        (true, slashed) => {
            let mut bare = message.clone();
            if let Some(address) = address_mut(&mut bare) {
                address.remove(0);
            }
            if slashed {
                Rewrite::Both(Box::new((bare, message)))
            } else {
                Rewrite::One(bare)
            }
        }
    }
}

/// The coalesce key of the bare copy of a frame sent in both spellings:
/// distinct from the key of the slashed one, which it would otherwise
/// replace in the queue.
pub(super) fn bare_key(key: &Option<Arc<str>>) -> Option<Arc<str>> {
    key.as_ref()
        .map(|key| Arc::from(key.strip_prefix('/').unwrap_or(key)))
}

#[cfg(test)]
mod tests;
