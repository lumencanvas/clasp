//! The WebSocket server's accept path.
//!
//! One task accepts TCP connections and does nothing else. Each connection
//! then gets its own task for the slow part: reading the request, answering
//! plain HTTP probes, and the WebSocket upgrade, all under one deadline
//! (`handshake_timeout`). At most `max_pending_handshakes` run at once; the
//! accept task waits for a slot before it accepts, so connections beyond
//! the cap wait in the listen backlog. Finished connections go to
//! `WebSocketServer::accept` through a bounded channel.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::handshake::server::{
    Request as HsRequest, Response as HsResponse,
};
use tracing::{debug, warn};

use super::{server_connection, tungstenite_config, WebSocketConfig};
use super::{WebSocketReceiver, WebSocketSender};
use crate::error::{Result, TransportError};

/// Connections the kernel may queue before `accept`. Linux and macOS cap
/// it at `somaxconn`.
const LISTEN_BACKLOG: u32 = 4096;

/// Idle time before TCP keepalive probes a connection, so a peer that
/// vanished without a FIN is found even when nothing is being sent.
const TCP_KEEPALIVE: Duration = Duration::from_secs(60);

/// Finished connections waiting for `accept`.
const READY_QUEUE: usize = 64;

pub(super) type Accepted = (WebSocketSender, WebSocketReceiver, SocketAddr);

/// The TLS a server's connections are wrapped in, if any.
#[derive(Clone, Default)]
pub(super) struct Tls(
    #[cfg(feature = "websocket-tls")] pub(super) Option<tokio_rustls::TlsAcceptor>,
);

/// Bind a listener with [`LISTEN_BACKLOG`].
pub(super) async fn bind(addr: &str) -> Result<TcpListener> {
    let addrs = tokio::net::lookup_host(addr)
        .await
        .map_err(|e| TransportError::ConnectionFailed(e.to_string()))?;
    let mut last = None;
    for addr in addrs {
        match bind_one(addr) {
            Ok(listener) => return Ok(listener),
            Err(e) => last = Some(e),
        }
    }
    Err(TransportError::ConnectionFailed(match last {
        Some(e) => e.to_string(),
        None => format!("{addr} resolved to no address"),
    }))
}

fn bind_one(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = if addr.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    // As std's TcpListener::bind does, so a restarted server can rebind a
    // port with connections still in TIME_WAIT.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(LISTEN_BACKLOG)
}

/// The accept task and the queue of finished connections it fills.
pub(super) struct Acceptor {
    pub(super) ready: mpsc::Receiver<Accepted>,
    task: JoinHandle<()>,
}

impl Acceptor {
    pub(super) fn start(listener: TcpListener, config: WebSocketConfig, tls: Tls) -> Self {
        let (tx, ready) = mpsc::channel(READY_QUEUE);
        let task = tokio::spawn(run(listener, Arc::new(config), tls, tx));
        Self { ready, task }
    }
}

impl Drop for Acceptor {
    fn drop(&mut self) {
        // Closes the listener. Handshakes in flight end at their deadline
        // or when they find nobody to hand their connection to.
        self.task.abort();
    }
}

async fn run(
    listener: TcpListener,
    config: Arc<WebSocketConfig>,
    tls: Tls,
    ready: mpsc::Sender<Accepted>,
) {
    let slots = Arc::new(Semaphore::new(config.max_pending_handshakes.max(1)));
    loop {
        let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
            return;
        };
        let (stream, addr) = match listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                // Out of file descriptors and the like: back off instead of
                // spinning on an error that will repeat at once.
                warn!("WebSocket accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        tune(&stream, addr);
        let config = Arc::clone(&config);
        let ready = ready.clone();
        let tls = tls.clone();
        let accepted = stats::started();
        tokio::spawn(async move {
            let upgraded = tokio::time::timeout(
                config.handshake_timeout,
                handshake(stream, addr, &config, tls),
            )
            .await;
            drop(slot);
            match upgraded {
                Ok(Ok(conn)) => {
                    stats::finished(accepted, "upgraded");
                    let _ = ready.send(conn).await;
                }
                Ok(Err(outcome)) => stats::finished(accepted, outcome),
                Err(_) => {
                    stats::finished(accepted, "timeout");
                    debug!(
                        "WebSocket handshake from {addr} did not finish in {:?}",
                        config.handshake_timeout
                    )
                }
            }
        });
    }
}

fn tune(stream: &TcpStream, addr: SocketAddr) {
    // Disable Nagle so small signal messages are not delayed waiting to
    // coalesce. CLASP is latency-sensitive and does its own batching.
    if let Err(e) = stream.set_nodelay(true) {
        warn!("Failed to set TCP_NODELAY on {addr}: {e}");
    }
    let keepalive = socket2::TcpKeepalive::new().with_time(TCP_KEEPALIVE);
    if let Err(e) = socket2::SockRef::from(stream).set_tcp_keepalive(&keepalive) {
        warn!("Failed to set TCP keepalive on {addr}: {e}");
    }
}

/// Read the request, answer a plain HTTP probe, or upgrade to WebSocket
/// (over TLS first, with `tls`). Without a connection, the outcome for the
/// metrics.
async fn handshake(
    mut stream: TcpStream,
    addr: SocketAddr,
    config: &WebSocketConfig,
    tls: Tls,
) -> std::result::Result<Accepted, &'static str> {
    // Peek at incoming bytes to detect plain HTTP requests. Load balancers,
    // health checkers, and platform routers may probe the WS port with
    // plain HTTP, not a WebSocket upgrade. Without this intercept,
    // tungstenite rejects them as bad handshakes.
    //
    // Use a 4 KiB buffer so that the Upgrade header is visible even when
    // reverse proxies (e.g. Caddy) forward many browser headers.
    let mut peek_buf = [0u8; 4096];
    match stream.peek(&mut peek_buf).await {
        Ok(0) => {
            debug!("Empty TCP probe from {addr}");
            let _ = stream.shutdown().await;
            return Err("empty");
        }
        Ok(n) => {
            if is_plain_http(&peek_buf[..n]) {
                debug!("Plain HTTP probe from {addr}, responding 200");
                // Take the request off the socket first: closing one with
                // unread bytes sends a reset, which can reach the client
                // before the answer does.
                let _ = stream.read(&mut peek_buf[..n]).await;
                let resp = "HTTP/1.1 200 OK\r\n\
                            Content-Type: text/plain\r\n\
                            Content-Length: 3\r\n\
                            Connection: close\r\n\r\nok\n";
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
                return Err("http_probe");
            }
        }
        Err(e) => {
            warn!("Peek error from {addr}: {e}");
            return Err("failed");
        }
    }

    #[cfg(feature = "websocket-tls")]
    if let Some(acceptor) = tls.0 {
        let stream = match acceptor.accept(stream).await {
            Ok(stream) => stream,
            Err(e) => {
                debug!("TLS handshake from {addr} failed: {e}");
                return Err("tls_failed");
            }
        };
        return upgrade(stream, addr, config).await;
    }
    #[cfg(not(feature = "websocket-tls"))]
    let _ = tls;
    upgrade(stream, addr, config).await
}

/// Upgrade to WebSocket with subprotocol negotiation, enforcing the
/// configured message and frame size limits.
// The tungstenite handshake callback returns a Result whose Err variant (an
// HTTP error response) is large; this is tungstenite's API shape, not ours.
#[allow(clippy::result_large_err)]
async fn upgrade<S>(
    stream: S,
    addr: SocketAddr,
    config: &WebSocketConfig,
) -> std::result::Result<Accepted, &'static str>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let subprotocol = config.subprotocol.clone();
    let ws_stream = tokio_tungstenite::accept_hdr_async_with_config(
        stream,
        |req: &HsRequest, mut response: HsResponse| {
            // Client may request several protocols, comma-separated.
            let requested = req
                .headers()
                .get("Sec-WebSocket-Protocol")
                .and_then(|p| p.to_str().ok());
            if let Some(protocols) = requested {
                if protocols.split(',').any(|p| p.trim() == subprotocol) {
                    if let Ok(value) = subprotocol.parse() {
                        response
                            .headers_mut()
                            .insert("Sec-WebSocket-Protocol", value);
                    }
                }
            }
            Ok(response)
        },
        Some(tungstenite_config(config)),
    )
    .await;
    match ws_stream {
        Ok(ws) => {
            debug!("WebSocket client connected from {addr}");
            let (sender, receiver) = server_connection(ws, config);
            Ok((sender, receiver, addr))
        }
        Err(e) => {
            debug!("WebSocket upgrade from {addr} failed: {e}");
            Err("failed")
        }
    }
}

/// Handshake metrics (feature `metrics`): handshakes in flight, how each
/// ended (`upgraded`, `timeout`, `failed`, `tls_failed`, `http_probe`,
/// `empty`), and the
/// time from TCP accept to a finished upgrade.
mod stats {
    use std::time::Instant;

    pub(super) fn started() -> Instant {
        #[cfg(feature = "metrics")]
        metrics::gauge!("clasp_ws_handshakes_pending").increment(1.0);
        Instant::now()
    }

    pub(super) fn finished(accepted: Instant, outcome: &'static str) {
        #[cfg(feature = "metrics")]
        {
            metrics::gauge!("clasp_ws_handshakes_pending").decrement(1.0);
            metrics::counter!("clasp_ws_handshakes_total", "outcome" => outcome).increment(1);
            if outcome == "upgraded" {
                metrics::histogram!("clasp_ws_handshake_seconds")
                    .record(accepted.elapsed().as_secs_f64());
            }
        }
        #[cfg(not(feature = "metrics"))]
        let _ = (accepted, outcome);
    }
}

/// Whether the first bytes of a request are plain HTTP, not a WebSocket
/// upgrade. Only non-GET methods are definitely not WebSocket. A GET
/// without `upgrade: websocket` is plain HTTP only if its header block is
/// complete; otherwise it may still be an upgrade and tungstenite decides.
fn is_plain_http(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    if text.starts_with("HEAD ") || text.starts_with("POST ") || text.starts_with("OPTIONS ") {
        return true;
    }
    if text.starts_with("GET ") {
        let lower = text.to_ascii_lowercase();
        return !lower.contains("upgrade: websocket") && lower.contains("\r\n\r\n");
    }
    false
}
