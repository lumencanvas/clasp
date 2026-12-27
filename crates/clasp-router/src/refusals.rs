//! What clients are told no: each ERROR the router sends in answer to
//! something a client asked (a HELLO, a write, a subscription, a request
//! over its rate limit), counted by code for the whole router and for the
//! session, with the last refused handshakes, so an operator can see why a
//! device cannot connect or write.
//!
//! Only answers count. A client that falls behind is told so with a 503
//! too; that shows as dropped messages
//! ([`SessionInfo::dropped`](crate::SessionInfo::dropped)), not here.
//! MQTT and OSC clients are answered in their own protocols and are not
//! counted.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use clasp_core::ErrorMessage;
use parking_lot::Mutex;

use crate::session::Peer;

/// How many refused handshakes the router keeps, newest first.
pub const REFUSED_HELLOS_KEPT: usize = 50;

/// One refusal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub at: SystemTime,
    pub code: u16,
    /// What the client was told.
    pub message: String,
    /// The address it was about, when the error names one.
    pub address: Option<String>,
}

impl Refusal {
    pub(crate) fn of(error: &ErrorMessage) -> Self {
        Self {
            at: SystemTime::now(),
            code: error.code,
            message: error.message.clone(),
            address: error.address.clone(),
        }
    }
}

/// The refusals of one code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusalCount {
    pub code: u16,
    pub count: u64,
    /// What the newest of them said.
    pub last_message: String,
}

/// A handshake the router refused. The client never had a session, so
/// this is the only place it shows.
#[derive(Clone, Debug)]
pub struct RefusedHello {
    /// The name the client gave in its HELLO.
    pub name: String,
    /// Where it connected from, when the transport says.
    pub peer: Option<Peer>,
    pub refusal: Refusal,
}

/// The router's count, shared by its deliverers.
#[derive(Default)]
pub(crate) struct Refusals {
    by_code: Mutex<BTreeMap<u16, (u64, String)>>,
    hellos: Mutex<VecDeque<RefusedHello>>,
}

impl Refusals {
    pub(crate) fn count(&self, code: u16, message: &str) {
        let mut by_code = self.by_code.lock();
        let (count, last) = by_code.entry(code).or_default();
        *count += 1;
        if last != message {
            *last = message.to_string();
        }
    }

    pub(crate) fn hello(&self, refused: RefusedHello) {
        self.count(refused.refusal.code, &refused.refusal.message);
        let mut hellos = self.hellos.lock();
        if hellos.len() == REFUSED_HELLOS_KEPT {
            hellos.pop_back();
        }
        hellos.push_front(refused);
    }

    /// Refusals since the router started, by code, lowest code first.
    pub(crate) fn by_code(&self) -> Vec<RefusalCount> {
        self.by_code
            .lock()
            .iter()
            .map(|(code, (count, last))| RefusalCount {
                code: *code,
                count: *count,
                last_message: last.clone(),
            })
            .collect()
    }

    pub(crate) fn hellos(&self) -> Vec<RefusedHello> {
        self.hellos.lock().iter().cloned().collect()
    }
}

/// One session's count and the last thing it was told no.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    count: AtomicU64,
    last: Mutex<Option<Refusal>>,
}

impl Tally {
    pub(crate) fn note(&self, refusal: Refusal) {
        self.count.fetch_add(1, Ordering::Relaxed);
        *self.last.lock() = Some(refusal);
    }

    pub(crate) fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    pub(crate) fn last(&self) -> Option<Refusal> {
        self.last.lock().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(name: &str, code: u16) -> RefusedHello {
        RefusedHello {
            name: name.into(),
            peer: None,
            refusal: Refusal::of(&ErrorMessage {
                code,
                message: "no".into(),
                address: None,
                correlation_id: None,
            }),
        }
    }

    #[test]
    fn refused_hellos_are_counted_and_the_newest_kept() {
        let refusals = Refusals::default();
        for i in 0..(REFUSED_HELLOS_KEPT + 5) {
            refusals.hello(hello(&format!("device-{i}"), 300));
        }
        refusals.count(301, "no write access");
        let counts: Vec<_> = refusals
            .by_code()
            .into_iter()
            .map(|c| (c.code, c.count, c.last_message))
            .collect();
        assert_eq!(
            counts,
            [
                (300, REFUSED_HELLOS_KEPT as u64 + 5, "no".to_string()),
                (301, 1, "no write access".to_string())
            ]
        );
        let kept = refusals.hellos();
        assert_eq!(kept.len(), REFUSED_HELLOS_KEPT);
        assert_eq!(kept[0].name, format!("device-{}", REFUSED_HELLOS_KEPT + 4));
    }

    #[test]
    fn a_tally_keeps_the_last_refusal() {
        let tally = Tally::default();
        for (code, address) in [(301, "/a"), (404, "/b")] {
            tally.note(Refusal::of(&ErrorMessage {
                code,
                message: "no".into(),
                address: Some(address.into()),
                correlation_id: None,
            }));
        }
        assert_eq!(tally.count(), 2);
        let last = tally.last().unwrap();
        assert_eq!((last.code, last.address.as_deref()), (404, Some("/b")));
    }
}
