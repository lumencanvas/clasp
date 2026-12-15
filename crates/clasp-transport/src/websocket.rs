//! WebSocket transport implementation

mod accept;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{handshake::client::generate_key, http::Request, protocol::Message as WsMessage},
};
use tracing::{debug, error, info, warn};

use crate::error::{Result, TransportError};
use crate::outbound::{DropPolicy, OutboundQueue, PushOutcome};
use crate::traits::{
    Transport, TransportEvent, TransportReceiver, TransportSender, TransportServer,
};

use clasp_core::WS_SUBPROTOCOL;

/// Default per-connection outbound queue capacity for WebSocket connections.
///
/// Paired with the signal-type drop policy: a slow consumer's queue fills at this
/// bound, then the policy keeps the right messages per type (coalesce parameters,
/// keep the stream tail, reject and eventually disconnect on events) rather than
/// buffering a large stale backlog. 256 matches the reference cluster
/// implementation's per-connection default.
///
/// Behavior change (was 1000): a bursty-but-not-sustained consumer now reaches
/// the drop policy sooner. For parameters and the real-time signal types this is
/// not a loss (latest value / real-time tail are preserved); for events it means
/// overflow feedback and slow-consumer disconnect arrive sooner. Override via
/// [`WebSocketConfig::channel_buffer_size`].
pub const DEFAULT_CHANNEL_BUFFER_SIZE: usize = 256;

/// Default maximum WebSocket message size: one CLASP frame, a payload of
/// at most 65535 bytes and a header of at most 12. Every CLASP message
/// travels in one WebSocket message, so anything larger is not CLASP, and
/// this bounds what one inbound message can make a server buffer (it was
/// 16 MiB). Override via [`WebSocketConfig::max_message_size`].
pub const DEFAULT_MAX_MESSAGE_SIZE: usize = 65_535 + 12;

/// Default maximum WebSocket frame size, the same as the message size.
pub const DEFAULT_MAX_FRAME_SIZE: usize = DEFAULT_MAX_MESSAGE_SIZE;

/// WebSocket configuration
#[derive(Debug, Clone)]
pub struct WebSocketConfig {
    /// Subprotocol to use
    pub subprotocol: String,
    /// Maximum size of a reassembled message. Inbound messages larger than
    /// this are rejected by the protocol layer with a capacity error rather
    /// than silently buffered, and the connection is closed.
    pub max_message_size: usize,
    /// Maximum size of a single frame.
    pub max_frame_size: usize,
    /// Ping interval in seconds
    pub ping_interval: u64,
    /// Channel buffer size for send/receive queues
    pub channel_buffer_size: usize,
    /// Server: how long a connection has to complete its WebSocket upgrade
    /// (including the time it takes to send the request) before it is
    /// closed.
    pub handshake_timeout: Duration,
    /// Server: most WebSocket upgrades in progress at once. Connections
    /// beyond it wait in the listen backlog.
    pub max_pending_handshakes: usize,
    /// Bytes of droppable messages (parameters, events, streams) queued for
    /// a peer before their drop policy applies.
    pub max_queued_bytes: usize,
    /// Bytes queued for a peer, reliable messages included. A reliable
    /// message that does not fit closes the connection: a peer that reads
    /// this far behind is not keeping up.
    pub max_reliable_bytes: usize,
    /// How long one write to the socket may wait for the peer before the
    /// connection is closed.
    pub write_timeout: Duration,
}

impl Default for WebSocketConfig {
    fn default() -> Self {
        Self {
            subprotocol: WS_SUBPROTOCOL.to_string(),
            max_message_size: DEFAULT_MAX_MESSAGE_SIZE,
            max_frame_size: DEFAULT_MAX_FRAME_SIZE,
            ping_interval: 30,
            channel_buffer_size: DEFAULT_CHANNEL_BUFFER_SIZE,
            handshake_timeout: Duration::from_secs(10),
            max_pending_handshakes: 1024,
            max_queued_bytes: 1024 * 1024,
            max_reliable_bytes: 8 * 1024 * 1024,
            write_timeout: Duration::from_secs(30),
        }
    }
}

/// Build a tungstenite protocol config from a [`WebSocketConfig`], wiring the
/// message and frame size limits so they are actually enforced.
// tungstenite's WebSocketConfig is `#[non_exhaustive]`, so struct-update
// syntax is not available to us and field assignment is the only option.
#[allow(clippy::field_reassign_with_default)]
fn tungstenite_config(
    config: &WebSocketConfig,
) -> tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
    let mut ws_config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    ws_config.max_message_size = Some(config.max_message_size);
    ws_config.max_frame_size = Some(config.max_frame_size);
    ws_config
}

/// Drain the outbound channel and write every currently-queued frame before
/// flushing once. Batching the flush across the drained frames amortizes the
/// write syscall over the whole queue, which is the dominant cost under
/// fan-out load (one flush per wake instead of one per message).
async fn write_drain_loop<S>(
    mut write: S,
    queue: Arc<Mutex<OutboundQueue<WsMessage>>>,
    notify: Arc<Notify>,
    closed: Arc<AtomicBool>,
    connected: Arc<Mutex<bool>>,
    shutdown: Arc<Notify>,
    write_timeout: Duration,
) where
    S: futures_util::Sink<WsMessage> + Unpin,
    <S as futures_util::Sink<WsMessage>>::Error: std::fmt::Display + 'static,
{
    loop {
        // Pull the whole backlog out under one lock, then write it without the
        // lock held so producers can keep enqueuing while we drain.
        let batch = queue.lock().take_all();

        if batch.is_empty() {
            // The sender was dropped or closed and there is nothing left to send.
            if closed.load(Ordering::Acquire) {
                break;
            }
            // notify_one stores a permit if a producer enqueued between the
            // take_all above and here, so this never misses a wake-up.
            notify.notified().await;
            continue;
        }

        let mut write_err = false;
        for msg in batch {
            if !bounded(write_timeout, write.feed(msg)).await {
                write_err = true;
                break;
            }
        }
        // One flush amortizes the write syscall over the whole drained batch.
        if !write_err && !bounded(write_timeout, write.flush()).await {
            write_err = true;
        }
        if write_err {
            // The peer is gone or not reading: close the connection, which
            // also stops the reader so the owner sees it end.
            *connected.lock() = false;
            shutdown.notify_one();
            return;
        }
    }

    // Best-effort: flush and close the sink so a clean Close reaches the peer.
    let _ = tokio::time::timeout(write_timeout, async {
        let _ = write.flush().await;
        let _ = write.close().await;
    })
    .await;
    *connected.lock() = false;
}

/// Whether a write failed only because the connection is already gone,
/// which happens whenever a client disconnects and is not worth a warning.
fn peer_gone<E: 'static>(e: &E) -> bool {
    use tokio_tungstenite::tungstenite::Error as WsError;
    let Some(e) = (e as &dyn std::any::Any).downcast_ref::<WsError>() else {
        return false;
    };
    match e {
        WsError::ConnectionClosed | WsError::AlreadyClosed => true,
        WsError::Io(io) => matches!(
            io.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::NotConnected
        ),
        _ => false,
    }
}

/// Run one write under the write timeout. `false` when it failed or made
/// no progress in time.
async fn bounded<E: std::fmt::Display + 'static>(
    limit: Duration,
    write: impl std::future::Future<Output = std::result::Result<(), E>>,
) -> bool {
    match tokio::time::timeout(limit, write).await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            if peer_gone(&e) {
                debug!("WebSocket write to a closed connection: {}", e);
            } else {
                warn!("WebSocket write error: {}", e);
            }
            false
        }
        Err(_) => {
            warn!("WebSocket write made no progress in {limit:?}; closing the connection");
            false
        }
    }
}

/// Create the outbound policy queue and writer task for one connection, and
/// return the [`WebSocketSender`] that feeds it. Shared by the client and server
/// paths so both use the same queue-and-drain machinery.
///
/// The returned `Notify` fires when the connection is closed from this side
/// for a fault (a write timed out or failed, or reliable messages overflowed
/// the queue); the reader stops on it.
fn spawn_writer<S>(
    write: S,
    config: &WebSocketConfig,
    connected: Arc<Mutex<bool>>,
    received: Arc<Mutex<Instant>>,
) -> (WebSocketSender, Arc<Notify>)
where
    S: futures_util::Sink<WsMessage> + Unpin + Send + 'static,
    <S as futures_util::Sink<WsMessage>>::Error: std::fmt::Display + 'static,
{
    let queue = Arc::new(Mutex::new(OutboundQueue::with_byte_limit(
        config.channel_buffer_size,
        config.max_queued_bytes,
        WsMessage::len,
    )));
    let notify = Arc::new(Notify::new());
    let closed = Arc::new(AtomicBool::new(false));
    let shutdown = Arc::new(Notify::new());

    tokio::spawn(write_drain_loop(
        write,
        Arc::clone(&queue),
        Arc::clone(&notify),
        Arc::clone(&closed),
        Arc::clone(&connected),
        Arc::clone(&shutdown),
        config.write_timeout,
    ));

    let sender = WebSocketSender {
        queue,
        notify,
        closed,
        connected,
        received,
        max_reliable_bytes: config.max_reliable_bytes,
        shutdown: Arc::clone(&shutdown),
    };
    (sender, shutdown)
}

/// The next frame from the peer, or `None` once the stream ends or this
/// side closed the connection for a fault (reported as a disconnect).
async fn next_or_shutdown<R, T>(
    read: &mut R,
    shutdown: &Notify,
    events: &mpsc::Sender<TransportEvent>,
) -> Option<T>
where
    R: futures_util::Stream<Item = T> + Unpin,
{
    tokio::select! {
        biased;
        _ = shutdown.notified() => {
            let _ = events
                .send(TransportEvent::Disconnected {
                    reason: Some("closed: the peer is not reading".to_string()),
                })
                .await;
            None
        }
        next = read.next() => next,
    }
}

/// WebSocket transport
pub struct WebSocketTransport {
    #[allow(dead_code)]
    config: WebSocketConfig,
}

impl WebSocketTransport {
    pub fn new() -> Self {
        Self {
            config: WebSocketConfig::default(),
        }
    }

    pub fn with_config(config: WebSocketConfig) -> Self {
        Self { config }
    }
}

impl Default for WebSocketTransport {
    fn default() -> Self {
        Self::new()
    }
}

/// WebSocket sender.
///
/// Outbound frames go through a bounded [`OutboundQueue`] drained by a writer
/// task. A `Notify` wakes the writer when frames are enqueued, and `closed`
/// tells it to drain and exit once the sender is closed or dropped.
pub struct WebSocketSender {
    queue: Arc<Mutex<OutboundQueue<WsMessage>>>,
    notify: Arc<Notify>,
    closed: Arc<AtomicBool>,
    connected: Arc<Mutex<bool>>,
    /// When the reader last saw a frame of any kind, pongs included.
    received: Arc<Mutex<Instant>>,
    /// Queued bytes past which a reliable message closes the connection.
    max_reliable_bytes: usize,
    /// Stops the reader when this side closes the connection for a fault.
    shutdown: Arc<Notify>,
}

impl WebSocketSender {
    /// Close the connection because the peer is too far behind: drop what
    /// is queued, stop the writer and the reader.
    fn abort(&self) {
        self.queue.lock().take_all();
        self.closed.store(true, Ordering::Release);
        *self.connected.lock() = false;
        self.notify.notify_one();
        self.shutdown.notify_one();
    }
}

#[async_trait]
impl TransportSender for WebSocketSender {
    async fn send(&self, data: Bytes) -> Result<()> {
        if !self.is_connected() {
            return Err(TransportError::NotConnected);
        }

        // Control and other reliable messages are never dropped: they pass
        // the droppable limits, up to max_reliable_bytes queued in all. Past
        // that the peer is not keeping up and the connection is closed,
        // rather than blocking the caller or buffering without bound.
        let admitted = self
            .queue
            .lock()
            .push_reliable(WsMessage::Binary(data.to_vec()), self.max_reliable_bytes);
        if !admitted {
            warn!(
                "Closing a WebSocket peer with {} bytes queued: it is not reading",
                self.max_reliable_bytes
            );
            self.abort();
            return Err(TransportError::BufferFull);
        }
        self.notify.notify_one();
        Ok(())
    }

    fn try_send(&self, data: Bytes) -> Result<()> {
        // Default droppable path: reject the newest message when full, matching
        // the prior plain-FIFO behavior.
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

        let outcome = self
            .queue
            .lock()
            .push(WsMessage::Binary(data.to_vec()), policy, key);
        // Wake the writer for anything that landed in the queue. Rejected and
        // WouldBlock did not enqueue, but an extra wake-up is harmless.
        self.notify.notify_one();
        Ok(outcome)
    }

    fn is_connected(&self) -> bool {
        *self.connected.lock()
    }

    fn send_keepalive(&self) -> bool {
        if !self.is_connected() {
            return false;
        }
        self.queue
            .lock()
            .push_unbounded(WsMessage::Ping(Vec::new()), None);
        self.notify.notify_one();
        true
    }

    fn last_received(&self) -> Option<Instant> {
        Some(*self.received.lock())
    }

    fn queued(&self) -> Option<crate::Queued> {
        Some(self.queue.lock().queued())
    }

    async fn close(&self) -> Result<()> {
        // Queue a Close frame so the peer sees a clean shutdown, then signal the
        // writer to drain and exit.
        self.queue
            .lock()
            .push_unbounded(WsMessage::Close(None), None);
        self.closed.store(true, Ordering::Release);
        self.notify.notify_one();
        *self.connected.lock() = false;
        Ok(())
    }
}

impl Drop for WebSocketSender {
    fn drop(&mut self) {
        // When the sender goes away without an explicit close, tell the writer to
        // drain any remaining frames and exit (the old mpsc did this implicitly
        // when its last sender dropped).
        self.closed.store(true, Ordering::Release);
        self.notify.notify_one();
    }
}

/// WebSocket receiver
pub struct WebSocketReceiver {
    rx: mpsc::Receiver<TransportEvent>,
}

#[async_trait]
impl TransportReceiver for WebSocketReceiver {
    async fn recv(&mut self) -> Option<TransportEvent> {
        self.rx.recv().await
    }
}

#[async_trait]
impl Transport for WebSocketTransport {
    type Sender = WebSocketSender;
    type Receiver = WebSocketReceiver;

    async fn connect(url: &str) -> Result<(Self::Sender, Self::Receiver)> {
        info!("Connecting to WebSocket: {}", url);

        // Parse the URL to extract host for the Host header
        let parsed_url =
            url::Url::parse(url).map_err(|e| TransportError::InvalidUrl(e.to_string()))?;

        let host = parsed_url
            .host_str()
            .ok_or_else(|| TransportError::InvalidUrl("Missing host in URL".to_string()))?;

        let host_header = if let Some(port) = parsed_url.port() {
            format!("{}:{}", host, port)
        } else {
            host.to_string()
        };

        // Build a complete WebSocket upgrade request with all required headers
        let ws_key = generate_key();
        let request = Request::builder()
            .method("GET")
            .uri(url)
            .header("Host", &host_header)
            .header("Upgrade", "websocket")
            .header("Connection", "Upgrade")
            .header("Sec-WebSocket-Key", &ws_key)
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Protocol", WS_SUBPROTOCOL)
            .body(())
            .map_err(|e| TransportError::InvalidUrl(e.to_string()))?;

        // Connect, enforcing the same message/frame size limits as the server
        // and disabling Nagle for low-latency small messages.
        let config = WebSocketConfig::default();
        let ws_config = tungstenite_config(&config);
        let (ws_stream, response) = connect_async_with_config(request, Some(ws_config), true)
            .await
            .map_err(|e| TransportError::ConnectionFailed(e.to_string()))?;

        debug!("WebSocket connected, response: {:?}", response.status());

        // Check subprotocol
        if let Some(protocol) = response.headers().get("Sec-WebSocket-Protocol") {
            debug!("Server subprotocol: {:?}", protocol);
        }

        // Split the WebSocket stream
        let (write, read) = ws_stream.split();

        // Inbound event channel; the outbound side uses the policy queue below.
        let (event_tx, event_rx) = mpsc::channel::<TransportEvent>(DEFAULT_CHANNEL_BUFFER_SIZE);

        let connected = Arc::new(Mutex::new(true));
        let connected_read = connected.clone();

        // Outbound: policy queue drained by a writer task (one flush per wake).
        let received = Arc::new(Mutex::new(Instant::now()));
        let received_read = Arc::clone(&received);
        let (sender, shutdown) = spawn_writer(write, &config, connected, received);

        // Spawn reader task
        let event_tx_clone = event_tx.clone();
        tokio::spawn(async move {
            let mut read = read;

            // Send connected event
            let _ = event_tx_clone.send(TransportEvent::Connected).await;

            while let Some(result) = next_or_shutdown(&mut read, &shutdown, &event_tx_clone).await {
                match result {
                    Ok(msg) => {
                        *received_read.lock() = Instant::now();
                        match msg {
                            WsMessage::Binary(data) => {
                                let _ = event_tx_clone
                                    .send(TransportEvent::Data(Bytes::from(data)))
                                    .await;
                            }
                            WsMessage::Text(text) => {
                                // Convert text to bytes (shouldn't happen in Clasp)
                                warn!("Received text message, converting to bytes");
                                let _ = event_tx_clone
                                    .send(TransportEvent::Data(Bytes::from(text)))
                                    .await;
                            }
                            WsMessage::Ping(data) => {
                                debug!("Received ping");
                                // Pong is handled automatically by tungstenite
                                let _ = data;
                            }
                            WsMessage::Pong(_) => {
                                debug!("Received pong");
                            }
                            WsMessage::Close(frame) => {
                                let reason = frame.map(|f| f.reason.to_string());
                                info!("WebSocket closed: {:?}", reason);
                                let _ = event_tx_clone
                                    .send(TransportEvent::Disconnected { reason })
                                    .await;
                                break;
                            }
                            WsMessage::Frame(_) => {
                                // Raw frame, ignore
                            }
                        }
                    }
                    Err(e) => {
                        error!("WebSocket read error: {}", e);
                        let _ = event_tx_clone
                            .send(TransportEvent::Error(e.to_string()))
                            .await;
                        let _ = event_tx_clone
                            .send(TransportEvent::Disconnected {
                                reason: Some(e.to_string()),
                            })
                            .await;
                        break;
                    }
                }
            }

            *connected_read.lock() = false;
        });

        let receiver = WebSocketReceiver { rx: event_rx };

        Ok((sender, receiver))
    }

    fn local_addr(&self) -> Option<SocketAddr> {
        None
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }
}

/// WebSocket server. Accepting and the WebSocket handshakes run in their
/// own tasks (see `accept`), started by the first call to
/// [`TransportServer::accept`], with the config set by then.
pub struct WebSocketServer {
    listener: Option<tokio::net::TcpListener>,
    local: SocketAddr,
    config: WebSocketConfig,
    acceptor: Option<accept::Acceptor>,
}

impl WebSocketServer {
    pub async fn bind(addr: &str) -> Result<Self> {
        let listener = accept::bind(addr).await?;
        let local = listener.local_addr().map_err(TransportError::Io)?;

        info!("WebSocket server listening on {}", addr);

        Ok(Self {
            listener: Some(listener),
            local,
            config: WebSocketConfig::default(),
            acceptor: None,
        })
    }

    pub fn with_config(mut self, config: WebSocketConfig) -> Self {
        self.config = config;
        self
    }
}

#[async_trait]
impl TransportServer for WebSocketServer {
    type Sender = WebSocketSender;
    type Receiver = WebSocketReceiver;

    async fn accept(&mut self) -> Result<(Self::Sender, Self::Receiver, SocketAddr)> {
        if self.acceptor.is_none() {
            let listener = self.listener.take().ok_or_else(|| {
                TransportError::ConnectionFailed("WebSocket listener is gone".to_string())
            })?;
            self.acceptor = Some(accept::Acceptor::start(listener, self.config.clone()));
        }
        let acceptor = self.acceptor.as_mut().expect("started above");
        acceptor.ready.recv().await.ok_or_else(|| {
            TransportError::ConnectionFailed("WebSocket accept task ended".to_string())
        })
    }

    fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.local)
    }

    async fn close(&self) -> Result<()> {
        // The listener closes when the server is dropped.
        Ok(())
    }
}

/// Sender and receiver for a connection the server has upgraded.
fn server_connection<S>(
    ws_stream: tokio_tungstenite::WebSocketStream<S>,
    config: &WebSocketConfig,
) -> (WebSocketSender, WebSocketReceiver)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    // Split the stream
    let (write, read) = ws_stream.split();

    // Inbound event channel; the outbound side uses the policy queue below.
    let buffer_size = config.channel_buffer_size;
    let (event_tx, event_rx) = mpsc::channel::<TransportEvent>(buffer_size);

    let connected = Arc::new(Mutex::new(true));
    let connected_read = connected.clone();

    // Outbound: policy queue drained by a writer task (one flush per wake).
    let received = Arc::new(Mutex::new(Instant::now()));
    let received_read = Arc::clone(&received);
    let (sender, shutdown) = spawn_writer(write, config, connected, received);

    // Spawn reader task
    let event_tx_clone = event_tx.clone();
    tokio::spawn(async move {
        let mut read = read;

        let _ = event_tx_clone.send(TransportEvent::Connected).await;

        while let Some(result) = next_or_shutdown(&mut read, &shutdown, &event_tx_clone).await {
            match result {
                Ok(msg) => {
                    // Any frame shows the peer is there. A pong never
                    // reaches the receiver, so this is how a reply to
                    // send_keepalive is seen.
                    *received_read.lock() = Instant::now();
                    match msg {
                        WsMessage::Binary(data) => {
                            let _ = event_tx_clone
                                .send(TransportEvent::Data(Bytes::from(data)))
                                .await;
                        }
                        WsMessage::Close(frame) => {
                            let reason = frame.map(|f| f.reason.to_string());
                            let _ = event_tx_clone
                                .send(TransportEvent::Disconnected { reason })
                                .await;
                            break;
                        }
                        WsMessage::Ping(_) | WsMessage::Pong(_) => {
                            // tungstenite auto-responds to Ping with Pong
                        }
                        WsMessage::Text(_) => {
                            debug!("Ignoring unexpected text WebSocket frame");
                        }
                        _ => {}
                    }
                }
                Err(e) => {
                    let _ = event_tx_clone
                        .send(TransportEvent::Disconnected {
                            reason: Some(e.to_string()),
                        })
                        .await;
                    break;
                }
            }
        }

        *connected_read.lock() = false;
    });

    (sender, WebSocketReceiver { rx: event_rx })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_websocket_config() {
        let config = WebSocketConfig::default();
        assert_eq!(config.subprotocol, "clasp");
    }

    #[test]
    fn a_write_to_a_closed_connection_is_not_a_fault() {
        use tokio_tungstenite::tungstenite::Error as WsError;
        assert!(super::peer_gone(&WsError::AlreadyClosed));
        assert!(super::peer_gone(&WsError::Io(std::io::Error::from(
            std::io::ErrorKind::BrokenPipe
        ))));
        // Running out of buffer space is a fault on this side.
        assert!(!super::peer_gone(&WsError::Io(
            std::io::Error::from_raw_os_error(55)
        )));
        assert!(!super::peer_gone(&"some other sink error"));
    }

    #[test]
    fn test_default_size_limits_are_bounded() {
        // The defaults must be bounded (to prevent node exhaustion) and well
        // above any realistic CLASP payload. Pins the 64KB-to-16MiB change.
        let config = WebSocketConfig::default();
        assert_eq!(config.max_message_size, DEFAULT_MAX_MESSAGE_SIZE);
        assert_eq!(config.max_frame_size, DEFAULT_MAX_FRAME_SIZE);
        assert_eq!(config.max_message_size, 65_535 + 12);
        assert!(config.max_frame_size <= config.max_message_size);
    }

    #[test]
    fn test_tungstenite_config_wires_limits() {
        let config = WebSocketConfig {
            max_message_size: 4096,
            max_frame_size: 2048,
            ..Default::default()
        };
        let ws = tungstenite_config(&config);
        assert_eq!(ws.max_message_size, Some(4096));
        assert_eq!(ws.max_frame_size, Some(2048));
    }
}
