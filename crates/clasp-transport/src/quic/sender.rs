//! The sending half of a QUIC stream: one writer task drains a queue that
//! is bounded in messages and bytes, as on WebSocket.
//!
//! Droppable messages follow their drop policy past the queue's limits.
//! Reliable ones pass them, up to `max_reliable_bytes` queued in all; past
//! that, or when a write makes no progress within `write_timeout`, the
//! connection is closed, which also ends its reader.

use super::QuicLimits;
use crate::error::{Result, TransportError};
use crate::outbound::{DropPolicy, OutboundQueue, PushOutcome};
use crate::traits::TransportSender;
use async_trait::async_trait;
use bytes::Bytes;
use parking_lot::Mutex;
use quinn::{Connection, SendStream, VarInt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tracing::warn;

/// Messages queued per connection before droppable ones are dropped.
const QUEUE_CAPACITY: usize = 256;

/// Application error code for a connection closed from this side because
/// the peer is not keeping up.
const CLOSE_NOT_READING: u32 = 1;

/// QUIC stream sender
pub struct QuicSender {
    queue: Arc<Mutex<OutboundQueue<Bytes>>>,
    notify: Arc<Notify>,
    closed: Arc<AtomicBool>,
    connected: Arc<Mutex<bool>>,
    connection: Connection,
    max_reliable_bytes: usize,
}

impl QuicSender {
    pub(super) fn spawn(
        send: SendStream,
        connection: Connection,
        connected: Arc<Mutex<bool>>,
        limits: &QuicLimits,
    ) -> Self {
        let queue = Arc::new(Mutex::new(OutboundQueue::with_byte_limit(
            QUEUE_CAPACITY,
            limits.max_queued_bytes,
            Bytes::len,
        )));
        let notify = Arc::new(Notify::new());
        let closed = Arc::new(AtomicBool::new(false));
        tokio::spawn(write_loop(
            send,
            connection.clone(),
            Arc::clone(&queue),
            Arc::clone(&notify),
            Arc::clone(&closed),
            Arc::clone(&connected),
            limits.write_timeout,
        ));
        Self {
            queue,
            notify,
            closed,
            connected,
            connection,
            max_reliable_bytes: limits.max_reliable_bytes,
        }
    }

    /// Close the connection because the peer is too far behind.
    fn abort(&self, reason: &str) {
        warn!(
            "Closing QUIC connection to {}: {reason}",
            self.connection.remote_address()
        );
        self.queue.lock().take_all();
        self.closed.store(true, Ordering::Release);
        *self.connected.lock() = false;
        self.connection
            .close(VarInt::from_u32(CLOSE_NOT_READING), reason.as_bytes());
        self.notify.notify_one();
    }
}

async fn write_loop(
    mut send: SendStream,
    connection: Connection,
    queue: Arc<Mutex<OutboundQueue<Bytes>>>,
    notify: Arc<Notify>,
    closed: Arc<AtomicBool>,
    connected: Arc<Mutex<bool>>,
    write_timeout: Duration,
) {
    loop {
        let batch = queue.lock().take_all();
        if batch.is_empty() {
            if closed.load(Ordering::Acquire) {
                break;
            }
            notify.notified().await;
            continue;
        }
        for data in batch {
            match tokio::time::timeout(write_timeout, send.write_all(&data)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    warn!("QUIC write failed: {e}");
                    *connected.lock() = false;
                    return;
                }
                Err(_) => {
                    warn!(
                        "QUIC write to {} made no progress in {write_timeout:?}; closing",
                        connection.remote_address()
                    );
                    *connected.lock() = false;
                    connection.close(VarInt::from_u32(CLOSE_NOT_READING), b"write stalled");
                    return;
                }
            }
        }
    }
    let _ = send.finish();
    *connected.lock() = false;
}

#[async_trait]
impl TransportSender for QuicSender {
    /// Queue a reliable message: never dropped, but past
    /// `max_reliable_bytes` queued the connection is closed.
    async fn send(&self, data: Bytes) -> Result<()> {
        if !self.is_connected() {
            return Err(TransportError::NotConnected);
        }
        let admitted = self
            .queue
            .lock()
            .push_reliable(data, self.max_reliable_bytes);
        if !admitted {
            self.abort("the peer is not reading");
            return Err(TransportError::BufferFull);
        }
        self.notify.notify_one();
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
        let outcome = self.queue.lock().push(data, policy, key);
        self.notify.notify_one();
        Ok(outcome)
    }

    fn is_connected(&self) -> bool {
        *self.connected.lock()
    }

    fn queued(&self) -> Option<crate::Queued> {
        Some(self.queue.lock().queued())
    }

    /// Finish the stream once what is queued is written.
    async fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::Release);
        self.notify.notify_one();
        Ok(())
    }
}
