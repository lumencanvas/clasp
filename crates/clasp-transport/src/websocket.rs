//! WebSocket transport implementation

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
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
use crate::traits::{
    Transport, TransportEvent, TransportReceiver, TransportSender, TransportServer,
};

use clasp_core::WS_SUBPROTOCOL;

/// Default channel buffer size for WebSocket connections
/// Larger buffers help prevent message drops under load
pub const DEFAULT_CHANNEL_BUFFER_SIZE: usize = 1000;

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
    mut send_rx: mpsc::Receiver<WsMessage>,
    connected: Arc<Mutex<bool>>,
) where
    S: futures_util::Sink<WsMessage> + Unpin,
    <S as futures_util::Sink<WsMessage>>::Error: std::fmt::Display,
{
    'outer: while let Some(first) = send_rx.recv().await {
        if let Err(e) = write.feed(first).await {
            error!("WebSocket write error: {}", e);
            break;
        }
        // Feed any frames already queued so they share a single flush.
        while let Ok(msg) = send_rx.try_recv() {
            if let Err(e) = write.feed(msg).await {
                error!("WebSocket write error: {}", e);
                break 'outer;
            }
        }
        if let Err(e) = write.flush().await {
            error!("WebSocket write flush error: {}", e);
            break;
        }
    }
    *connected.lock() = false;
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

/// WebSocket sender
pub struct WebSocketSender {
    tx: mpsc::Sender<WsMessage>,
    connected: Arc<Mutex<bool>>,
}

#[async_trait]
impl TransportSender for WebSocketSender {
    async fn send(&self, data: Bytes) -> Result<()> {
        if !self.is_connected() {
            return Err(TransportError::NotConnected);
        }

        self.tx
            .send(WsMessage::Binary(data.to_vec()))
            .await
            .map_err(|e| TransportError::SendFailed(e.to_string()))
    }

    fn try_send(&self, data: Bytes) -> Result<()> {
        if !self.is_connected() {
            return Err(TransportError::NotConnected);
        }

        self.tx
            .try_send(WsMessage::Binary(data.to_vec()))
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => TransportError::BufferFull,
                mpsc::error::TrySendError::Closed(_) => TransportError::ConnectionClosed,
            })
    }

    fn is_connected(&self) -> bool {
        *self.connected.lock()
    }

    async fn close(&self) -> Result<()> {
        let _ = self.tx.send(WsMessage::Close(None)).await;
        *self.connected.lock() = false;
        Ok(())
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

        // Create channels with larger buffers for better load handling
        let (send_tx, send_rx) = mpsc::channel::<WsMessage>(DEFAULT_CHANNEL_BUFFER_SIZE);
        let (event_tx, event_rx) = mpsc::channel::<TransportEvent>(DEFAULT_CHANNEL_BUFFER_SIZE);

        let connected = Arc::new(Mutex::new(true));
        let connected_write = connected.clone();
        let connected_read = connected.clone();

        // Spawn writer task with batched draining (one flush per wake).
        tokio::spawn(write_drain_loop(write, send_rx, connected_write));

        // Spawn reader task
        let event_tx_clone = event_tx.clone();
        tokio::spawn(async move {
            let mut read = read;

            // Send connected event
            let _ = event_tx_clone.send(TransportEvent::Connected).await;

            while let Some(result) = read.next().await {
                match result {
                    Ok(msg) => {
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

        let sender = WebSocketSender {
            tx: send_tx,
            connected,
        };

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

        // Create channels with configurable buffer size for better load handling
        let buffer_size = self.config.channel_buffer_size;
        let (send_tx, send_rx) = mpsc::channel::<WsMessage>(buffer_size);
        let (event_tx, event_rx) = mpsc::channel::<TransportEvent>(buffer_size);

        let connected = Arc::new(Mutex::new(true));
        let connected_write = connected.clone();
        let connected_read = connected.clone();

        // Spawn writer task with batched draining (one flush per wake).
        tokio::spawn(write_drain_loop(write, send_rx, connected_write));

        // Spawn reader task
        let event_tx_clone = event_tx.clone();
        tokio::spawn(async move {
            let mut read = read;

            let _ = event_tx_clone.send(TransportEvent::Connected).await;

            while let Some(result) = read.next().await {
                match result {
                    Ok(msg) => match msg {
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
                    },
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

        let sender = WebSocketSender {
            tx: send_tx,
            connected,
        };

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
