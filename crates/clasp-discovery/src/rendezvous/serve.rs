//! Serving the rendezvous API with timeouts: a client gets
//! `header_read_timeout` from connecting to send its request's headers,
//! and a request gets `request_timeout` to be answered (408 after that).
//! Each connection carries one HTTP/1 request, so an idle keep-alive
//! connection cannot be held open either, and a connection is closed
//! `header_read_timeout` plus twice `request_timeout` after it was
//! accepted, so a client that does not read its answer cannot hold it.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::http::Request;
use axum::Router;
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use tokio::net::TcpListener;
use tower::ServiceExt;
use tower_http::timeout::TimeoutLayer;
use tracing::{debug, warn};

/// Accept connections on `listener` and serve `router` on each, until the
/// listener fails for good.
pub(super) async fn run(
    listener: TcpListener,
    router: Router,
    header_read: Duration,
    request: Duration,
) -> Infallible {
    let service = tower::ServiceBuilder::new()
        .layer(TimeoutLayer::new(request))
        .service(router);
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                // Out of file descriptors, most likely: back off.
                warn!("Rendezvous accept error: {}", e);
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let service = service.clone();
        let deadline = tokio::time::Instant::now() + header_read + request * 2;
        tokio::spawn(async move {
            // Hyper's header timeout starts at the first byte, so a client
            // that sends nothing is bounded here.
            let mut first = [0u8; 1];
            match tokio::time::timeout(header_read, stream.peek(&mut first)).await {
                Ok(Ok(n)) if n > 0 => {}
                _ => return,
            }
            let service = hyper::service::service_fn(move |mut req: Request<Incoming>| {
                req.extensions_mut().insert(ConnectInfo(peer));
                service.clone().oneshot(req)
            });
            let mut builder = Builder::new(TokioExecutor::new()).http1_only();
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(header_read)
                .keep_alive(false);
            let serving = builder.serve_connection(TokioIo::new(stream), service);
            match tokio::time::timeout_at(deadline, serving).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => debug!("Rendezvous connection from {} ended: {}", peer, e),
                Err(_) => debug!("Rendezvous connection from {} timed out; closed", peer),
            }
        });
    }
}
