//! Transport trait definitions

use async_trait::async_trait;
use bytes::Bytes;
use std::net::SocketAddr;
use std::sync::Arc;

use crate::error::Result;
use crate::outbound::{DropPolicy, PushOutcome, Queued};

/// Events that can occur on a transport
#[derive(Debug, Clone)]
pub enum TransportEvent {
    /// Connection established
    Connected,
    /// Connection closed (clean or error)
    Disconnected { reason: Option<String> },
    /// Data received
    Data(Bytes),
    /// Error occurred
    Error(String),
}

/// Trait for sending data
#[async_trait]
pub trait TransportSender: Send + Sync {
    /// Send data (blocking if buffer is full)
    async fn send(&self, data: Bytes) -> Result<()>;

    /// Try to send data without blocking
    /// Returns Ok(()) if sent, Err with BufferFull if the channel is full
    fn try_send(&self, data: Bytes) -> Result<()>;

    /// Try to send data without blocking, applying a per-message drop policy
    /// when the outbound queue is full.
    ///
    /// `policy` chooses what happens under pressure (coalesce by `key`, drop the
    /// oldest queued message, or drop this one) and the returned [`PushOutcome`]
    /// reports what happened so the caller can account for any dropped or
    /// coalesced message. `key` is the coalesce key (e.g. a parameter address)
    /// and is only consulted for [`DropPolicy::Coalesce`].
    ///
    /// The default implementation ignores the policy and behaves like
    /// [`try_send`](Self::try_send): a plain FIFO mailbox that rejects the new
    /// message when full. Transports with a policy-aware queue override this.
    fn try_send_classified(
        &self,
        data: Bytes,
        _policy: DropPolicy,
        _key: Option<Arc<str>>,
    ) -> Result<PushOutcome> {
        match self.try_send(data) {
            Ok(()) => Ok(PushOutcome::Queued),
            Err(crate::error::TransportError::BufferFull) => Ok(PushOutcome::Rejected),
            Err(e) => Err(e),
        }
    }

    /// Check if connected
    fn is_connected(&self) -> bool;

    /// Close the sender
    async fn close(&self) -> Result<()>;

    /// Ask the peer for a sign of life below the CLASP protocol, if the
    /// transport has a way to: a WebSocket ping, which the peer's WebSocket
    /// stack answers by itself. That reaches clients that do not answer a
    /// CLASP PING. Returns `false` if the transport has no such probe.
    ///
    /// The default has none.
    fn send_keepalive(&self) -> bool {
        false
    }

    /// When anything last arrived from the peer, counting what never reaches
    /// the receiver, such as replies to [`send_keepalive`](Self::send_keepalive).
    /// `None` if the transport does not track it.
    ///
    /// The default does not track it.
    fn last_received(&self) -> Option<std::time::Instant> {
        None
    }

    /// Messages and bytes waiting in the outbound queue, for metrics.
    /// `None` if the transport has no queue of its own.
    ///
    /// The default has none.
    fn queued(&self) -> Option<Queued> {
        None
    }
}

/// Trait for receiving data
#[async_trait]
pub trait TransportReceiver: Send {
    /// Receive the next event
    async fn recv(&mut self) -> Option<TransportEvent>;
}

/// A boxed receiver, for code that picks its transport at run time.
#[async_trait]
impl<R: TransportReceiver + ?Sized> TransportReceiver for Box<R> {
    async fn recv(&mut self) -> Option<TransportEvent> {
        (**self).recv().await
    }
}

/// Main transport trait
#[async_trait]
pub trait Transport: Send + Sync {
    /// The sender type for this transport
    type Sender: TransportSender;
    /// The receiver type for this transport
    type Receiver: TransportReceiver;

    /// Connect to a remote endpoint
    async fn connect(addr: &str) -> Result<(Self::Sender, Self::Receiver)>
    where
        Self: Sized;

    /// Get the local address (if applicable)
    fn local_addr(&self) -> Option<SocketAddr>;

    /// Get the remote address (if applicable)
    fn remote_addr(&self) -> Option<SocketAddr>;
}

/// Trait for transport servers (listeners)
#[async_trait]
pub trait TransportServer: Send + Sync {
    /// The sender type for accepted connections
    type Sender: TransportSender;
    /// The receiver type for accepted connections
    type Receiver: TransportReceiver;

    /// Accept a new connection
    async fn accept(&mut self) -> Result<(Self::Sender, Self::Receiver, SocketAddr)>;

    /// Get the local address
    fn local_addr(&self) -> Result<SocketAddr>;

    /// Close the server
    async fn close(&self) -> Result<()>;
}
