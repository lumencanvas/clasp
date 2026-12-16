//! GET: one address's current value, asked of the router.
//!
//! The reply is a one-entry SNAPSHOT, the message the router also sends
//! after WELCOME and after each SUBSCRIBE, and those can hold a value older
//! than one this client has written since. A router whose WELCOME lists
//! `getid` (5.0 and later) echoes the id each GET carries, so a GET ends
//! only with its own reply. An older router gets GETs without an id, and a
//! GET ends with the next snapshot entry for its address, as in 4.5.

use clasp_core::error::ErrorCode;
use clasp_core::{ErrorMessage, GetMessage, Message, SnapshotMessage, Value};
use dashmap::DashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::oneshot;
use tracing::debug;

use super::Clasp;
use crate::error::{ClientError, Result};

/// The WELCOME feature by which a router says it echoes GET ids.
const GET_ID_FEATURE: &str = "getid";

/// How long a GET waits for its reply.
const GET_TIMEOUT: Duration = Duration::from_secs(5);

/// How a GET ends: the value, `None` for an address with no value
/// (ERROR 201), or the router's refusal.
type Reply = std::result::Result<Option<Value>, ErrorMessage>;

struct Waiting {
    address: String,
    reply: oneshot::Sender<Reply>,
}

/// The GETs waiting for their reply, by id.
#[derive(Default)]
pub(super) struct PendingGets {
    waiting: DashMap<u32, Waiting>,
    /// Whether the router echoes GET ids: its WELCOME listed `getid`.
    correlated: AtomicBool,
}

impl PendingGets {
    /// Take note of a connection's WELCOME. Each connection's counts: a
    /// reconnect may reach a router of another version.
    pub(super) fn welcome(&self, features: &[String]) {
        let correlated = features.iter().any(|f| f == GET_ID_FEATURE);
        self.correlated.store(correlated, Ordering::SeqCst);
    }

    fn correlated(&self) -> bool {
        self.correlated.load(Ordering::SeqCst)
    }

    fn open(&self, id: u32, address: &str) -> oneshot::Receiver<Reply> {
        let (reply, rx) = oneshot::channel();
        let address = address.to_string();
        self.waiting.insert(id, Waiting { address, reply });
        rx
    }

    fn close(&self, id: u32) {
        self.waiting.remove(&id);
    }

    /// The GET to send for waiting GET `id`: with the id only to a router
    /// that echoes it.
    fn request(&self, id: u32, address: &str) -> Message {
        Message::Get(GetMessage {
            address: address.to_string(),
            correlation_id: self.correlated().then_some(id),
        })
    }

    /// End the GETs `snapshot` answers.
    pub(super) fn snapshot(&self, snapshot: &SnapshotMessage) {
        match snapshot.correlation_id {
            Some(id) => {
                let Some((_, waiting)) = self.waiting.remove(&id) else {
                    return;
                };
                let value = snapshot
                    .params
                    .iter()
                    .find(|p| p.address == waiting.address)
                    .map(|p| p.value.clone());
                let _ = waiting.reply.send(Ok(value));
            }
            None if !self.correlated() => {
                for param in &snapshot.params {
                    self.end_all(&param.address, || Ok(Some(param.value.clone())));
                }
            }
            None => {}
        }
    }

    /// End the GET `error` answers: ERROR 201 (no value) or a refusal
    /// carrying the GET's id. A router that does not echo ids sends ERROR
    /// 201 with the GET's address only.
    pub(super) fn error(&self, error: &ErrorMessage) {
        let not_found = error.code == ErrorCode::AddressNotFound as u16;
        let reply = || {
            if not_found {
                Ok(None)
            } else {
                Err(error.clone())
            }
        };
        if self.correlated() {
            let Some(id) = error.correlation_id else {
                return;
            };
            match self.waiting.remove(&id) {
                Some((_, waiting)) => {
                    let _ = waiting.reply.send(reply());
                }
                None if not_found => {
                    debug!("No value at {:?} (its GET already ended)", error.address)
                }
                None => {}
            }
        } else if not_found {
            if let Some(address) = &error.address {
                self.end_all(address, reply);
            }
        }
    }

    /// End every GET of `address` with `reply()`.
    fn end_all(&self, address: &str, reply: impl Fn() -> Reply) {
        let ids: Vec<u32> = self
            .waiting
            .iter()
            .filter(|w| w.address == address)
            .map(|w| *w.key())
            .collect();
        for id in ids {
            if let Some((_, waiting)) = self.waiting.remove(&id) {
                let _ = waiting.reply.send(reply());
            }
        }
    }
}

impl Clasp {
    /// Get current value (cached while a subscription keeps it current, else asked for).
    ///
    /// An address with no value fails at once with
    /// `ClientError::Other("no value at ...")` on a router that supports it
    /// (5.0 and later); an older router does not answer, and the call fails
    /// with [`ClientError::Timeout`] after 5 s. Use
    /// [`get_optional`](Self::get_optional) to tell the two apart.
    pub async fn get(&self, address: &str) -> Result<Value> {
        self.get_optional(address)
            .await?
            .ok_or_else(|| ClientError::Other(format!("no value at {}", address)))
    }

    /// Get current value (as [`get`](Self::get)), or `None` if the router says
    /// the address has no value (or none this client may see). Routers older
    /// than 5.0 do not answer for such an address, so against them this
    /// fails with [`ClientError::Timeout`] after 5 s instead.
    ///
    /// A 5.0 router answers each GET with its own reply, so the value is at
    /// least as new as anything this client wrote before asking, and a GET
    /// it refuses (no read scope) fails at once with the router's error. A
    /// GET still waiting when the connection drops is asked again after
    /// the reconnect.
    pub async fn get_optional(&self, address: &str) -> Result<Option<Value>> {
        if let Some(value) = self.current(address) {
            return Ok(Some(value));
        }

        let id = self.next_request_id();
        let rx = self.pending_gets.open(id, address);
        if let Err(e) = self
            .send_message(&self.pending_gets.request(id, address))
            .await
        {
            self.pending_gets.close(id);
            return Err(e);
        }

        let reply = tokio::time::timeout(GET_TIMEOUT, rx).await;
        self.pending_gets.close(id);
        match reply {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(refused))) => Err(ClientError::Other(format!(
                "GET {} refused ({}): {}",
                address, refused.code, refused.message
            ))),
            Ok(Err(_)) => Err(ClientError::Other("Get cancelled".to_string())),
            Err(_) => Err(ClientError::Timeout),
        }
    }

    /// Ask again for the GETs still waiting, on a new connection: their
    /// replies were lost with the old one.
    pub(super) async fn resend_gets(&self) -> Result<()> {
        let waiting: Vec<(u32, String)> = self
            .pending_gets
            .waiting
            .iter()
            .map(|w| (*w.key(), w.address.clone()))
            .collect();
        for (id, address) in waiting {
            self.send_message(&self.pending_gets.request(id, &address))
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::ParamValue;

    fn snapshot(value: i64, correlation_id: Option<u32>) -> SnapshotMessage {
        SnapshotMessage {
            params: vec![ParamValue {
                address: "/x".to_string(),
                value: Value::Int(value),
                revision: 1,
                writer: None,
                timestamp: None,
            }],
            correlation_id,
        }
    }

    fn pending(correlated: bool) -> PendingGets {
        let gets = PendingGets::default();
        let features = if correlated {
            vec![GET_ID_FEATURE.to_string()]
        } else {
            vec![]
        };
        gets.welcome(&features);
        gets
    }

    fn error(code: u16, correlation_id: Option<u32>) -> ErrorMessage {
        ErrorMessage {
            code,
            message: "m".to_string(),
            address: Some("/x".to_string()),
            correlation_id,
        }
    }

    #[test]
    fn a_get_ends_only_with_its_own_reply() {
        let gets = pending(true);
        let mut rx = gets.open(3, "/x");
        gets.snapshot(&snapshot(1, None));
        gets.snapshot(&snapshot(1, Some(4)));
        assert!(rx.try_recv().is_err(), "ended by another snapshot");
        gets.snapshot(&snapshot(2, Some(3)));
        assert_eq!(rx.try_recv().unwrap().unwrap(), Some(Value::Int(2)));
    }

    #[test]
    fn two_gets_of_one_address_each_get_their_reply() {
        let gets = pending(true);
        let mut first = gets.open(1, "/x");
        let mut second = gets.open(2, "/x");
        gets.snapshot(&snapshot(20, Some(2)));
        gets.snapshot(&snapshot(10, Some(1)));
        assert_eq!(first.try_recv().unwrap().unwrap(), Some(Value::Int(10)));
        assert_eq!(second.try_recv().unwrap().unwrap(), Some(Value::Int(20)));
    }

    #[test]
    fn without_getid_a_get_ends_with_the_next_entry_for_its_address() {
        let gets = pending(false);
        let mut first = gets.open(1, "/x");
        let mut second = gets.open(2, "/x");
        assert!(matches!(
            gets.request(1, "/x"),
            Message::Get(GetMessage {
                correlation_id: None,
                ..
            })
        ));
        gets.snapshot(&snapshot(5, None));
        assert_eq!(first.try_recv().unwrap().unwrap(), Some(Value::Int(5)));
        assert_eq!(second.try_recv().unwrap().unwrap(), Some(Value::Int(5)));
    }

    #[test]
    fn a_miss_and_a_refusal_end_the_get_they_name() {
        let gets = pending(true);
        let mut missed = gets.open(1, "/x");
        let mut refused = gets.open(2, "/x");
        gets.error(&error(201, Some(1)));
        gets.error(&error(301, Some(2)));
        assert_eq!(missed.try_recv().unwrap().unwrap(), None);
        assert_eq!(refused.try_recv().unwrap().unwrap_err().code, 301);
    }

    /// An ERROR with another request's id, or none, ends no GET.
    #[test]
    fn an_error_for_something_else_ends_no_get() {
        let gets = pending(true);
        let mut rx = gets.open(1, "/x");
        gets.error(&error(301, Some(9)));
        gets.error(&error(301, None));
        gets.error(&error(201, None));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn without_getid_a_miss_ends_the_gets_of_its_address() {
        let gets = pending(false);
        let mut rx = gets.open(1, "/x");
        gets.error(&error(301, None));
        assert!(rx.try_recv().is_err(), "a 4.5 refusal names no GET");
        gets.error(&error(201, None));
        assert_eq!(rx.try_recv().unwrap().unwrap(), None);
    }
}
