//! A QUIC client that stalls holds up no one else.

use super::*;
use clasp_core::HelloMessage;
use clasp_transport::quic::QuicConfig;
use clasp_transport::QuicTransport;

fn certificate() -> (Vec<u8>, Vec<u8>) {
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    (cert.der().to_vec(), key_pair.serialize_der())
}

async fn serve() -> (Arc<Router>, SocketAddr) {
    let router = Arc::new(Router::default());
    let addr: SocketAddr = {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.local_addr().unwrap()
    };
    let (cert, key) = certificate();
    let serving = Arc::clone(&router);
    tokio::spawn(async move { serving.serve_quic(addr, cert, key).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    (router, addr)
}

/// A client whose HELLO over a new QUIC connection was answered in time,
/// kept open; `None` if it was not, or the connection was refused.
async fn says_hello(addr: SocketAddr) -> Option<impl Sized> {
    let client = QuicTransport::new_client_with_config(QuicConfig::insecure()).unwrap();
    let connection = client.connect(addr, "localhost").await.ok()?;
    let (sender, mut receiver) = connection.open_bi().await.ok()?;
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "quic".to_string(),
        features: vec![],
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.ok()?;
    let answered = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(event) = receiver.recv().await {
            if matches!(event, TransportEvent::Data(_)) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    answered.then_some(OpenClient(client, connection, sender, receiver))
}

/// Held to keep the connection open.
#[allow(dead_code)]
struct OpenClient<S, R>(QuicTransport, clasp_transport::QuicConnection, S, R);

/// The server waited for each connection's stream in its accept loop, so
/// a client that connected and never opened one stopped every later
/// client from being served.
#[tokio::test]
async fn a_client_that_never_opens_a_stream_blocks_no_one() {
    let (router, addr) = serve().await;
    let stalled = QuicTransport::new_client_with_config(QuicConfig::insecure()).unwrap();
    let _held = stalled.connect(addr, "localhost").await.unwrap();
    assert!(
        says_hello(addr).await.is_some(),
        "a second client was not served"
    );
    router.stop();
}

#[tokio::test]
async fn quic_is_held_to_max_sessions() {
    let router = Arc::new(Router::new(RouterConfig {
        max_sessions: 1,
        ..RouterConfig::default()
    }));
    let addr: SocketAddr = {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.local_addr().unwrap()
    };
    let (cert, key) = certificate();
    let serving = Arc::clone(&router);
    tokio::spawn(async move { serving.serve_quic(addr, cert, key).await });
    tokio::time::sleep(Duration::from_millis(200)).await;

    let _first = says_hello(addr).await.expect("the first session is served");
    assert!(
        says_hello(addr).await.is_none(),
        "a second session past max_sessions"
    );
    router.stop();
}
