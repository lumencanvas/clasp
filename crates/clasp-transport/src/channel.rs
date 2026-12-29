//! Both ends of a connection inside one process, for a client that runs in
//! the router's own program (a bridge the relay hosts, a test). What one
//! end sends, the other receives, in order, through the same bounded queue
//! and drop policies as a WebSocket connection, without a socket, TLS or
//! a port.
//!
//! An end closes when its sender is closed or dropped: the other end
//! receives what was already sent, then a disconnect. When an end's
//! receiver is dropped, the other end's sender reports not connected.

use async_trait::async_trait;
use bytes::Bytes;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Notify;

use crate::error::{Result, TransportError};
use crate::outbound::{DropPolicy, OutboundQueue, PushOutcome, Queued};
use crate::traits::{TransportEvent, TransportReceiver, TransportSender};

/// Limits of each direction's queue.
#[derive(Debug, Clone, Copy)]
pub struct ChannelConfig {
    /// Messages queued at most before droppable ones are dropped.
    pub capacity: usize,
    /// Bytes queued at most before droppable ones are dropped.
    pub max_bytes: usize,
    /// Bytes queued past which a reliable message closes the connection,
    /// as a peer that does not read.
    pub max_reliable_bytes: usize,
}

impl Default for ChannelConfig {
    fn default() -> Self {
        Self {
            capacity: 1024,
            max_bytes: 4 * 1024 * 1024,
            max_reliable_bytes: 16 * 1024 * 1024,
        }
    }
}

/// One direction: a queue, and whether its sender or receiver has gone.
struct Direction {
    queue: Mutex<OutboundQueue<Bytes>>,
    ready: Notify,
    /// The sender closed or was dropped: nothing more arrives.
    closed: AtomicBool,
    /// The receiver was dropped: nothing sent is read.
    deaf: AtomicBool,
    max_reliable_bytes: usize,
}

impl Direction {
    fn new(config: ChannelConfig) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(OutboundQueue::with_byte_limit(
                config.capacity,
                config.max_bytes,
                Bytes::len,
            )),
            ready: Notify::new(),
            closed: AtomicBool::new(false),
            deaf: AtomicBool::new(false),
            max_reliable_bytes: config.max_reliable_bytes,
        })
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.ready.notify_one();
    }
}

/// Sends to the other end.
pub struct ChannelSender {
    to: Arc<Direction>,
}

/// Receives from the other end.
pub struct ChannelReceiver {
    from: Arc<Direction>,
    told: bool,
}

/// One end of the connection.
pub type ChannelEnd = (ChannelSender, ChannelReceiver);

/// A connected pair of ends.
pub fn channel_pair(config: ChannelConfig) -> (ChannelEnd, ChannelEnd) {
    let (a_to_b, b_to_a) = (Direction::new(config), Direction::new(config));
    let a = (
        ChannelSender {
            to: Arc::clone(&a_to_b),
        },
        ChannelReceiver {
            from: Arc::clone(&b_to_a),
            told: false,
        },
    );
    let b = (
        ChannelSender { to: b_to_a },
        ChannelReceiver {
            from: a_to_b,
            told: false,
        },
    );
    (a, b)
}

#[async_trait]
impl TransportSender for ChannelSender {
    async fn send(&self, data: Bytes) -> Result<()> {
        if !self.is_connected() {
            return Err(TransportError::NotConnected);
        }
        let admitted = self
            .to
            .queue
            .lock()
            .push_reliable(data, self.to.max_reliable_bytes);
        if !admitted {
            // The other end is not reading: close, as a WebSocket does.
            self.to.queue.lock().take_all();
            self.to.close();
            return Err(TransportError::BufferFull);
        }
        self.to.ready.notify_one();
        Ok(())
    }

    fn try_send(&self, data: Bytes) -> Result<()> {
        match self.try_send_classified(data, DropPolicy::DropNewest, None)? {
            PushOutcome::Rejected => Err(TransportError::BufferFull),
            _ => Ok(()),
        }
    }

    fn try_send_classified(
        &self,
        data: Bytes,
        policy: DropPolicy,
        key: Option<Arc<str>>,
    ) -> Result<PushOutcome> {
        if !self.is_connected() {
            return Err(TransportError::NotConnected);
        }
        let outcome = self.to.queue.lock().push(data, policy, key);
        self.to.ready.notify_one();
        Ok(outcome)
    }

    fn is_connected(&self) -> bool {
        !self.to.closed.load(Ordering::Acquire) && !self.to.deaf.load(Ordering::Acquire)
    }

    async fn close(&self) -> Result<()> {
        self.to.close();
        Ok(())
    }

    fn queued(&self) -> Option<Queued> {
        Some(self.to.queue.lock().queued())
    }
}

impl Drop for ChannelSender {
    fn drop(&mut self) {
        self.to.close();
    }
}

#[async_trait]
impl TransportReceiver for ChannelReceiver {
    async fn recv(&mut self) -> Option<TransportEvent> {
        loop {
            // Taken before the check, so a send or close in between is not
            // missed: notify_one keeps a permit for the next wait.
            let ready = self.from.ready.notified();
            if let Some(data) = self.from.queue.lock().pop_front() {
                return Some(TransportEvent::Data(data));
            }
            if self.from.closed.load(Ordering::Acquire) {
                if self.told {
                    return None;
                }
                self.told = true;
                return Some(TransportEvent::Disconnected { reason: None });
            }
            ready.await;
        }
    }
}

impl Drop for ChannelReceiver {
    fn drop(&mut self) {
        self.from.deaf.store(true, Ordering::Release);
        self.from.queue.lock().take_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn next(rx: &mut ChannelReceiver) -> Option<TransportEvent> {
        tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("an event in time")
    }

    #[tokio::test]
    async fn each_end_receives_what_the_other_sent_in_order() {
        let ((a_tx, mut a_rx), (b_tx, mut b_rx)) = channel_pair(ChannelConfig::default());
        a_tx.send(Bytes::from_static(b"one")).await.unwrap();
        a_tx.try_send(Bytes::from_static(b"two")).unwrap();
        b_tx.send(Bytes::from_static(b"back")).await.unwrap();
        for want in [&b"one"[..], b"two"] {
            match next(&mut b_rx).await {
                Some(TransportEvent::Data(d)) => assert_eq!(&d[..], want),
                other => panic!("expected data, got {other:?}"),
            }
        }
        assert!(
            matches!(next(&mut a_rx).await, Some(TransportEvent::Data(d)) if &d[..] == b"back")
        );
    }

    #[tokio::test]
    async fn a_closed_end_is_read_to_the_end_then_disconnects() {
        let ((a_tx, _a_rx), (_b_tx, mut b_rx)) = channel_pair(ChannelConfig::default());
        a_tx.send(Bytes::from_static(b"last")).await.unwrap();
        drop(a_tx);
        assert!(matches!(
            next(&mut b_rx).await,
            Some(TransportEvent::Data(_))
        ));
        assert!(matches!(
            next(&mut b_rx).await,
            Some(TransportEvent::Disconnected { .. })
        ));
        assert!(next(&mut b_rx).await.is_none());
    }

    #[tokio::test]
    async fn a_waiting_receiver_wakes_for_a_later_send() {
        let ((a_tx, _a_rx), (_b_tx, mut b_rx)) = channel_pair(ChannelConfig::default());
        let reader = tokio::spawn(async move { b_rx.recv().await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        a_tx.send(Bytes::from_static(b"late")).await.unwrap();
        let got = tokio::time::timeout(Duration::from_secs(1), reader)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(got, Some(TransportEvent::Data(_))));
    }

    #[tokio::test]
    async fn a_gone_reader_or_a_full_queue_ends_sending() {
        let ((a_tx, _a_rx), (_b_tx, b_rx)) = channel_pair(ChannelConfig::default());
        drop(b_rx);
        assert!(!a_tx.is_connected());
        assert!(a_tx.send(Bytes::from_static(b"x")).await.is_err());

        let small = ChannelConfig {
            capacity: 2,
            max_bytes: 1024,
            max_reliable_bytes: 8,
        };
        let ((a_tx, _a_rx), (_b_tx, _b_rx)) = channel_pair(small);
        a_tx.try_send(Bytes::from_static(b"1")).unwrap();
        a_tx.try_send(Bytes::from_static(b"2")).unwrap();
        assert!(
            a_tx.try_send(Bytes::from_static(b"3")).is_err(),
            "full drops the newest"
        );
        assert!(a_tx.send(Bytes::from(vec![0u8; 16])).await.is_err());
        assert!(
            !a_tx.is_connected(),
            "a reliable message past the limit closes it"
        );
    }
}
