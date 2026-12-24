//! The task that writes the client's queued frames to its transport.
//!
//! `set`, `emit` and the rest return once their frame is on the queue, so
//! `close` has to let the task write what is queued before it closes the
//! transport, or the last messages a program sends before exiting are lost.
//! The client holds the only strong handle to the queue; the receive loop
//! and the P2P forwarder hold weak ones. Dropping the strong handle closes
//! the queue, the task writes what is left and ends, and `close` waits for
//! that, up to [`CLOSE_FLUSH`].

use bytes::Bytes;
use clasp_core::{codec, Message};
use clasp_transport::TransportSender;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::error;

/// Longest `close` waits for queued frames to be written.
pub(super) const CLOSE_FLUSH: Duration = Duration::from_secs(2);

/// Write each frame from `rx` to `sender`, in order, until the queue closes
/// and is empty or a write fails.
pub(super) fn spawn<S>(sender: Arc<S>, mut rx: mpsc::Receiver<Bytes>) -> JoinHandle<()>
where
    S: TransportSender + ?Sized + 'static,
{
    tokio::spawn(async move {
        while let Some(data) = rx.recv().await {
            if let Err(e) = sender.send(data).await {
                error!("Send error: {}", e);
                break;
            }
        }
    })
}

/// Wait for a send task to finish writing, up to [`CLOSE_FLUSH`].
pub(super) async fn flush(task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
        let _ = tokio::time::timeout(CLOSE_FLUSH, task).await;
    }
}

/// Answer a server PING with a PONG on the connection's send queue.
///
/// A router sends PING to ask an idle client whether it is still there and
/// disconnects one that stays silent, so a client that is only quiet must
/// answer. If the queue is full the client is busy sending, and that traffic
/// already shows the router it is alive.
pub(super) fn answer_ping(msg: &Message, outbound: Option<&mpsc::Sender<Bytes>>) {
    if !matches!(msg, Message::Ping) {
        return;
    }
    if let (Some(outbound), Ok(pong)) = (outbound, codec::encode(&Message::Pong)) {
        let _ = outbound.try_send(pong);
    }
}
