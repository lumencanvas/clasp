//! Serving the relay's HTTP apps (auth, admin, health, metrics,
//! rendezvous), each with timeouts: a client gets `HEADER_READ_TIMEOUT`
//! from connecting to send its request's headers, and a request gets
//! `REQUEST_TIMEOUT` to be answered (408 after that), so slow or idle
//! clients cannot hold connections and tasks open. These listeners see
//! little traffic, so each connection carries one HTTP/1 request; an idle
//! keep-alive connection would otherwise have no bound. A connection is
//! closed the header timeout plus twice the request timeout after it was
//! accepted, so a client that does not read its answer cannot hold it.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use axum::extract::ConnectInfo;
use axum::http::{Request, Response, StatusCode};
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use tower::{Service, ServiceExt};
use tower_http::timeout::TimeoutLayer;

/// How long a client gets to send a request's headers.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a request gets to be answered.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Timeouts of one listener.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub header_read: Duration,
    pub request: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            header_read: HEADER_READ_TIMEOUT,
            request: REQUEST_TIMEOUT,
        }
    }
}

/// Bind `addr` and serve `app` in the background with the default
/// timeouts. Binding happens before this returns, so a port in use fails
/// startup.
pub async fn spawn(name: &'static str, addr: SocketAddr, app: axum::Router) -> anyhow::Result<()> {
    serve(name, addr, app, Timeouts::default())
        .await
        .map(|_| ())
}

/// [`spawn`] for any HTTP service (such as another axum version's
/// router), with the given timeouts. Returns the bound address.
pub async fn serve<S, B>(
    name: &'static str,
    addr: SocketAddr,
    service: S,
    timeouts: Timeouts,
) -> anyhow::Result<SocketAddr>
where
    S: Service<Request<Incoming>, Response = Response<B>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    B: http_body::Body + Default + Send + 'static,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("{name}: cannot listen on {addr}"))?;
    let local = listener.local_addr()?;
    tracing::info!("{}: http://{}", name, local);
    let service = tower::ServiceBuilder::new()
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            timeouts.request,
        ))
        .service(service);
    tokio::spawn(async move {
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(e) => {
                    // Out of file descriptors, most likely: back off.
                    tracing::warn!("{} accept error: {}", name, e);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let service = service.clone();
            let deadline =
                tokio::time::Instant::now() + timeouts.header_read + timeouts.request * 2;
            tokio::spawn(async move {
                // Hyper's header timeout starts at the first byte, so a
                // client that sends nothing is bounded here.
                let mut first = [0u8; 1];
                match tokio::time::timeout(timeouts.header_read, stream.peek(&mut first)).await {
                    Ok(Ok(n)) if n > 0 => {}
                    _ => return,
                }
                let service = hyper::service::service_fn(move |mut req: Request<Incoming>| {
                    req.extensions_mut().insert(ConnectInfo(peer));
                    // Also bare, for services on another axum version
                    // (rendezvous), whose ConnectInfo is another type.
                    req.extensions_mut().insert(peer);
                    service.clone().oneshot(req)
                });
                let mut builder = Builder::new(TokioExecutor::new()).http1_only();
                builder
                    .http1()
                    .timer(TokioTimer::new())
                    .header_read_timeout(timeouts.header_read)
                    .keep_alive(false);
                let serving = builder.serve_connection(TokioIo::new(stream), service);
                match tokio::time::timeout_at(deadline, serving).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::debug!("{} connection from {} ended: {}", name, peer, e),
                    Err(_) => {
                        tracing::debug!("{} connection from {} timed out; closed", name, peer)
                    }
                }
            });
        }
    });
    Ok(local)
}
