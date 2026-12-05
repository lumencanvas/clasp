//! WebSocket transport implementation

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        handshake::{
            client::generate_key,
            server::{Request as HsRequest, Response as HsResponse},
        },
        http::Request,
        protocol::Message as WsMessage,
    },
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

/// Default maximum WebSocket message size (16 MiB).
///
/// This bounds the memory a single inbound message can consume so a peer
/// cannot exhaust the node, while staying far above any realistic CLASP
/// signal payload. Override via [`WebSocketConfig::max_message_size`].
pub const DEFAULT_MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

/// Default maximum WebSocket frame size (4 MiB).
pub const DEFAULT_MAX_FRAME_SIZE: usize = 4 * 1024 * 1024;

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
}

impl Default for WebSocketConfig {
    fn default() -> Self {
        Self {
            subprotocol: WS_SUBPROTOCOL.to_string(),
            max_message_size: DEFAULT_MAX_MESSAGE_SIZE,
            max_frame_size: DEFAULT_MAX_FRAME_SIZE,
            ping_interval: 30,
            channel_buffer_size: DEFAULT_CHANNEL_BUFFER_SIZE,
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
) where
    S: futures_util::Sink<WsMessage> + Unpin,
    <S as futures_util::Sink<WsMessage>>::Error: std::fmt::Display,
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
            if let Err(e) = write.feed(msg).await {
                error!("WebSocket write error: {}", e);
                write_err = true;
                break;
            }
        }
        // One flush amortizes the write syscall over the whole drained batch.
        if !write_err {
            if let Err(e) = write.flush().await {
                error!("WebSocket write flush error: {}", e);
                write_err = true;
            }
        }
        if write_err {
            break;
        }
    }

    // Best-effort: flush and close the sink so a clean Close reaches the peer.
    let _ = write.flush().await;
    let _ = write.close().await;
    *connected.lock() = false;
}

/// Create the outbound policy queue and writer task for one connection, and
/// return the [`WebSocketSender`] that feeds it. Shared by the client and server
/// paths so both use the same queue-and-drain machinery.
fn spawn_writer<S>(
    write: S,
    capacity: usize,
    connected: Arc<Mutex<bool>>,
    received: Arc<Mutex<Instant>>,
) -> WebSocketSender
where
    S: futures_util::Sink<WsMessage> + Unpin + Send + 'static,
    <S as futures_util::Sink<WsMessage>>::Error: std::fmt::Display,
{
    let queue = Arc::new(Mutex::new(OutboundQueue::new(capacity)));
    let notify = Arc::new(Notify::new());
    let closed = Arc::new(AtomicBool::new(false));

    tokio::spawn(write_drain_loop(
        write,
        Arc::clone(&queue),
        Arc::clone(&notify),
        Arc::clone(&closed),
        Arc::clone(&connected),
    ));

    WebSocketSender {
        queue,
        notify,
        closed,
        connected,
        received,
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
}

#[async_trait]
impl TransportSender for WebSocketSender {
    async fn send(&self, data: Bytes) -> Result<()> {
        if !self.is_connected() {
            return Err(TransportError::NotConnected);
        }

        // Control and other reliable messages are never dropped: admit them past
        // the capacity bound. Reliable traffic is low volume, so the queue stays
        // bounded in practice, and this avoids blocking the caller (and the
        // deadlock surface of an async backpressure wait).
        self.queue
            .lock()
            .push_unbounded(WsMessage::Binary(data.to_vec()), None);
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
        let ws_config = tungstenite_config(&WebSocketConfig::default());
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
        let sender = spawn_writer(write, DEFAULT_CHANNEL_BUFFER_SIZE, connected, received);

        // Spawn reader task
        let event_tx_clone = event_tx.clone();
        tokio::spawn(async move {
            let mut read = read;

            // Send connected event
            let _ = event_tx_clone.send(TransportEvent::Connected).await;

            while let Some(result) = read.next().await {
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

/// WebSocket server
pub struct WebSocketServer {
    listener: tokio::net::TcpListener,
    config: WebSocketConfig,
}

impl WebSocketServer {
    pub async fn bind(addr: &str) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| TransportError::ConnectionFailed(e.to_string()))?;

        info!("WebSocket server listening on {}", addr);

        Ok(Self {
            listener,
            config: WebSocketConfig::default(),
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

    // The tungstenite handshake callback returns a Result whose Err variant
    // (an HTTP error response) is large; this is tungstenite's API shape, not
    // ours.
    #[allow(clippy::result_large_err)]
    async fn accept(&mut self) -> Result<(Self::Sender, Self::Receiver, SocketAddr)> {
        let (stream, addr) = loop {
            let (mut stream, addr) = self
                .listener
                .accept()
                .await
                .map_err(|e| TransportError::ConnectionFailed(e.to_string()))?;

            // Peek at incoming bytes to detect plain HTTP requests.
            // Load balancers, health checkers, and platform routers may probe
            // the WS port with plain HTTP — not a WebSocket upgrade. Without
            // this intercept, tungstenite rejects them as bad handshakes.
            //
            // Use a 4 KiB buffer so that the Upgrade header is visible even
            // when reverse proxies (e.g. Caddy) forward many browser headers.
            let mut peek_buf = [0u8; 4096];
            match stream.peek(&mut peek_buf).await {
                Ok(n) if n > 0 => {
                    if let Ok(text) = std::str::from_utf8(&peek_buf[..n]) {
                        let lower = text.to_ascii_lowercase();
                        // Only non-GET methods are definitely not WebSocket.
                        // GET requests without "upgrade: websocket" are plain
                        // HTTP only if the header block is complete (contains
                        // the blank line terminator "\r\n\r\n").  If the peek
                        // didn't capture the full headers we must assume it
                        // could still be a WebSocket upgrade and let
                        // tungstenite handle it.
                        let is_definitely_not_ws = if text.starts_with("HEAD ")
                            || text.starts_with("POST ")
                            || text.starts_with("OPTIONS ")
                        {
                            true
                        } else if text.starts_with("GET ") {
                            let has_upgrade = lower.contains("upgrade: websocket");
                            let headers_complete = lower.contains("\r\n\r\n");
                            !has_upgrade && headers_complete
                        } else {
                            false
                        };

                        if is_definitely_not_ws {
                            info!("Plain HTTP probe from {}, responding 200", addr);
                            let resp = "HTTP/1.1 200 OK\r\n\
                                        Content-Type: text/plain\r\n\
                                        Content-Length: 3\r\n\
                                        Connection: close\r\n\r\nok\n";
                            let _ = stream.try_write(resp.as_bytes());
                            let _ = stream.shutdown().await;
                            continue;
                        }
                    }
                }
                Ok(_) => {
                    // Empty peek — TCP probe, just close
                    info!("Empty TCP probe from {}", addr);
                    let _ = stream.shutdown().await;
                    continue;
                }
                Err(e) => {
                    warn!("Peek error from {}: {}", addr, e);
                    let _ = stream.shutdown().await;
                    continue;
                }
            }

            break (stream, addr);
        };

        debug!("Accepted TCP connection from {}", addr);

        // Disable Nagle so small signal messages are not delayed waiting to
        // coalesce. CLASP is latency-sensitive and does its own batching.
        if let Err(e) = stream.set_nodelay(true) {
            warn!("Failed to set TCP_NODELAY on {}: {}", addr, e);
        }

        // Upgrade to WebSocket with subprotocol negotiation, enforcing the
        // configured message and frame size limits.
        let subprotocol = self.config.subprotocol.clone();
        let ws_config = tungstenite_config(&self.config);
        let ws_stream = tokio_tungstenite::accept_hdr_async_with_config(
            stream,
            |req: &HsRequest, mut response: HsResponse| {
                // Check if client requested our subprotocol
                if let Some(protocols) = req.headers().get("Sec-WebSocket-Protocol") {
                    if let Ok(protocols_str) = protocols.to_str() {
                        // Client may request multiple protocols, comma-separated
                        let requested: Vec<&str> =
                            protocols_str.split(',').map(|s| s.trim()).collect();
                        if requested.contains(&subprotocol.as_str()) {
                            // Add our subprotocol to the response
                            response
                                .headers_mut()
                                .insert("Sec-WebSocket-Protocol", subprotocol.parse().unwrap());
                        }
                    }
                }
                Ok(response)
            },
            Some(ws_config),
        )
        .await
        .map_err(|e| TransportError::ConnectionFailed(e.to_string()))?;

        info!("WebSocket client connected from {}", addr);

        // Split the stream
        let (write, read) = ws_stream.split();

        // Inbound event channel; the outbound side uses the policy queue below.
        let buffer_size = self.config.channel_buffer_size;
        let (event_tx, event_rx) = mpsc::channel::<TransportEvent>(buffer_size);

        let connected = Arc::new(Mutex::new(true));
        let connected_read = connected.clone();

        // Outbound: policy queue drained by a writer task (one flush per wake).
        let received = Arc::new(Mutex::new(Instant::now()));
        let received_read = Arc::clone(&received);
        let sender = spawn_writer(write, buffer_size, connected, received);

        // Spawn reader task
        let event_tx_clone = event_tx.clone();
        tokio::spawn(async move {
            let mut read = read;

            let _ = event_tx_clone.send(TransportEvent::Connected).await;

            while let Some(result) = read.next().await {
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

        let receiver = WebSocketReceiver { rx: event_rx };

        Ok((sender, receiver, addr))
    }

    fn local_addr(&self) -> Result<SocketAddr> {
        self.listener.local_addr().map_err(TransportError::Io)
    }

    async fn close(&self) -> Result<()> {
        // TCP listener doesn't need explicit close
        Ok(())
    }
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
    fn test_default_size_limits_are_bounded() {
        // The defaults must be bounded (to prevent node exhaustion) and well
        // above any realistic CLASP payload. Pins the 64KB-to-16MiB change.
        let config = WebSocketConfig::default();
        assert_eq!(config.max_message_size, DEFAULT_MAX_MESSAGE_SIZE);
        assert_eq!(config.max_frame_size, DEFAULT_MAX_FRAME_SIZE);
        assert_eq!(config.max_message_size, 16 * 1024 * 1024);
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
