//! Reading a server connection on the caller's task.
//!
//! A client connection has a reader task that feeds a channel. A server
//! connection does not: the router's session task calls `recv`, which reads
//! the socket itself. That saves a task, a channel and a wakeup per message
//! on every connection the relay serves.
//!
//! `recv` is cancel safe, as a channel receiver is: the router awaits it in
//! a `select!` next to shutdown and eviction. Waiting on the stream and on
//! the shutdown signal loses nothing when dropped, and a frame is handled
//! in full before the next await.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use parking_lot::Mutex;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};
use tracing::debug;

use crate::TransportEvent;

type Frames = Pin<Box<dyn Stream<Item = Result<WsMessage, WsError>> + Send>>;

pub(super) struct Reader {
    frames: Frames,
    /// Fires when this side closes the connection for a fault.
    shutdown: Arc<Notify>,
    connected: Arc<Mutex<bool>>,
    /// When a frame of any kind last arrived, pongs included.
    received: Arc<Mutex<Instant>>,
    started: bool,
    done: bool,
}

impl Reader {
    pub(super) fn new<R>(
        frames: R,
        shutdown: Arc<Notify>,
        connected: Arc<Mutex<bool>>,
        received: Arc<Mutex<Instant>>,
    ) -> Self
    where
        R: Stream<Item = Result<WsMessage, WsError>> + Send + 'static,
    {
        Self {
            frames: Box::pin(frames),
            shutdown,
            connected,
            received,
            started: false,
            done: false,
        }
    }

    /// The events a reader task would have sent: `Connected` first, then
    /// data, then at most one `Disconnected`, then `None`.
    pub(super) async fn recv(&mut self) -> Option<TransportEvent> {
        if self.done {
            return None;
        }
        if !self.started {
            self.started = true;
            return Some(TransportEvent::Connected);
        }
        loop {
            let next = tokio::select! {
                biased;
                _ = self.shutdown.notified() => {
                    return self.end(Some("closed: the peer is not reading".to_string()));
                }
                next = self.frames.next() => next,
            };
            let frame = match next {
                None => {
                    self.finish();
                    return None;
                }
                Some(Err(e)) => return self.end(Some(e.to_string())),
                Some(Ok(frame)) => frame,
            };
            // Any frame shows the peer is there. A pong never reaches the
            // caller, so this is how a reply to a keepalive is seen.
            *self.received.lock() = Instant::now();
            match frame {
                WsMessage::Binary(data) => return Some(TransportEvent::Data(Bytes::from(data))),
                WsMessage::Close(frame) => return self.end(frame.map(|f| f.reason.to_string())),
                WsMessage::Text(_) => debug!("Ignoring unexpected text WebSocket frame"),
                // tungstenite answers a Ping with a Pong itself.
                _ => {}
            }
        }
    }

    fn end(&mut self, reason: Option<String>) -> Option<TransportEvent> {
        self.finish();
        Some(TransportEvent::Disconnected { reason })
    }

    fn finish(&mut self) {
        self.done = true;
        *self.connected.lock() = false;
    }
}
