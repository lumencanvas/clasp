//! Serving CLASP over QUIC. Each new connection's handshake, and its wait
//! for the client to open the CLASP stream, runs in its own task under a
//! deadline, at most `max_pending_handshakes` at once, so a client that
//! stalls holds up no one else. `max_sessions` is enforced as on other
//! transports.

use super::*;
use clasp_transport::quic::QuicIncoming;
use clasp_transport::{QuicSender, QuicTransport};
use tokio::sync::{mpsc, Semaphore};

/// Established connections waiting for the accept loop.
const READY_QUEUE: usize = 64;

type Ready = (QuicSender, clasp_transport::QuicReceiver, SocketAddr);

impl Router {
    /// Serve using a QuicTransport server.
    pub(super) async fn serve_quic_transport(&self, server: QuicTransport) -> Result<()> {
        self.prepare_event_log().await?;
        // Mailbox and state subjects before the first connection, as in
        // `serve_on`.
        self.presence.ensure_mailbox(&self.bus_interest).await;
        self.bus_interest.ensure_state_sync(&self.pod_id).await;

        *self.running.write() = true;

        // A QUIC-only server needs the gesture flush and cleanup tasks too.
        // Subscribe to shutdown first, for the reason given in `serve_on`.
        let mut shutdown_rx = self.shutdown.subscribe();
        self.ensure_background_tasks();

        let limits = server.limits().clone();
        let slots = Arc::new(Semaphore::new(limits.max_pending_handshakes.max(1)));
        let (ready_tx, mut ready_rx) = mpsc::channel::<Ready>(READY_QUEUE);

        while *self.running.read() {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    info!("Router shutting down, no longer accepting QUIC connections");
                    break;
                }
                Some((sender, receiver, addr)) = ready_rx.recv() => {
                    if self.at_session_limit(addr) {
                        // Dropping the sender and receiver closes the stream.
                        continue;
                    }
                    info!("QUIC connection from {}", addr);
                    self.handle_connection(Arc::new(sender), receiver, addr);
                }
                incoming = server.incoming() => match incoming {
                    Ok(incoming) => {
                        self.start_handshake(incoming, &slots, &ready_tx, limits.handshake_timeout);
                    }
                    Err(e) => {
                        error!("QUIC accept error: {}", e);
                    }
                },
            }
        }

        Ok(())
    }

    fn at_session_limit(&self, addr: SocketAddr) -> bool {
        let current = self.sessions.len();
        let full = self.config.max_sessions > 0 && current >= self.config.max_sessions;
        if full {
            warn!(
                "Rejecting QUIC connection from {}: max sessions reached ({}/{})",
                addr, current, self.config.max_sessions
            );
        }
        full
    }

    /// Run the handshake and wait for the CLASP stream in a task of its own.
    fn start_handshake(
        &self,
        incoming: QuicIncoming,
        slots: &Arc<Semaphore>,
        ready: &mpsc::Sender<Ready>,
        deadline: Duration,
    ) {
        let addr = incoming.remote_address();
        if self.at_session_limit(addr) {
            incoming.refuse();
            return;
        }
        let Ok(slot) = Arc::clone(slots).try_acquire_owned() else {
            warn!(
                "Refusing QUIC connection from {}: too many handshakes",
                addr
            );
            incoming.refuse();
            return;
        };
        let ready = ready.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let established = tokio::time::timeout(deadline, async {
                let connection = incoming.establish().await?;
                let (sender, receiver) = connection.accept_bi().await?;
                Ok::<_, clasp_transport::TransportError>((sender, receiver))
            })
            .await;
            match established {
                Ok(Ok((sender, receiver))) => {
                    let _ = ready.send((sender, receiver, addr)).await;
                }
                Ok(Err(e)) => debug!("QUIC connection from {} failed: {}", addr, e),
                Err(_) => debug!(
                    "QUIC connection from {} did not open a stream in time",
                    addr
                ),
            }
        });
    }
}
