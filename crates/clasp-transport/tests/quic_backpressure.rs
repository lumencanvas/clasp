//! What a QUIC server queues for a peer that does not read is bounded, and
//! a write that makes no progress ends the connection. Before, every
//! droppable message spawned a task of its own and a reliable send waited
//! on the peer without limit.

#![cfg(feature = "quic")]

use bytes::Bytes;
use clasp_transport::quic::{QuicLimits, QuicTransport, CLASP_ALPN};
use clasp_transport::{QuicSender, TransportSender};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// A server-side sender to a client that opened a stream and never reads
/// it, and the client, kept alive. The client is plain quinn: a
/// `QuicTransport` client reads its streams into a channel of its own.
async fn stalled_peer(limits: QuicLimits) -> (QuicSender, impl Sized) {
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert_der = cert.der().to_vec();
    let addr: SocketAddr = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let server = QuicTransport::new_server(addr, cert_der.clone(), key_pair.serialize_der())
        .unwrap()
        .with_limits(limits);

    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls::pki_types::CertificateDer::from(cert_der))
        .unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut crypto = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    crypto.alpn_protocols = vec![CLASP_ALPN.to_vec()];
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(crypto).unwrap();
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(crypto)));

    let client_side = tokio::spawn(async move {
        let connection = endpoint.connect(addr, "localhost").unwrap().await.unwrap();
        let (mut send, recv) = connection.open_bi().await.unwrap();
        // The server sees the stream once it carries data.
        send.write_all(b"x").await.unwrap();
        (endpoint, connection, send, recv)
    });
    let connection = server.accept().await.unwrap();
    let (sender, _receiver) = connection.accept_bi().await.unwrap();
    let client = client_side.await.unwrap();
    (sender, (server, connection, client))
}

#[tokio::test]
async fn reliable_messages_past_the_byte_limit_close_the_connection() {
    let (sender, _peer) = stalled_peer(QuicLimits {
        max_reliable_bytes: 512 * 1024,
        ..QuicLimits::default()
    })
    .await;
    let chunk = Bytes::from(vec![7u8; 60 * 1024]);
    let refused = tokio::time::timeout(Duration::from_secs(5), async {
        for _ in 0..1000 {
            if sender.send(chunk.clone()).await.is_err() {
                return true;
            }
            tokio::task::yield_now().await;
        }
        false
    })
    .await;
    assert_eq!(
        refused,
        Ok(true),
        "60 MB queued for a peer that never reads"
    );
    assert!(!sender.is_connected());
}

#[tokio::test]
async fn a_write_that_makes_no_progress_times_out() {
    let (sender, _peer) = stalled_peer(QuicLimits {
        write_timeout: Duration::from_millis(500),
        max_reliable_bytes: 64 * 1024 * 1024,
        ..QuicLimits::default()
    })
    .await;
    let chunk = Bytes::from(vec![7u8; 60 * 1024]);
    // Far more than the peer's flow-control window.
    for _ in 0..100 {
        let sent = tokio::time::timeout(Duration::from_secs(1), sender.send(chunk.clone())).await;
        assert!(matches!(sent, Ok(Ok(()))), "a send waited on the peer");
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!sender.is_connected(), "a stalled write never timed out");
}

#[tokio::test]
async fn droppable_messages_are_bounded_in_bytes() {
    let (sender, _peer) = stalled_peer(QuicLimits {
        max_queued_bytes: 256 * 1024,
        ..QuicLimits::default()
    })
    .await;
    let chunk = Bytes::from(vec![7u8; 60 * 1024]);
    let rejected = (0..512)
        .filter(|_| sender.try_send(chunk.clone()).is_err())
        .count();
    assert!(rejected > 400, "only {rejected} of 512 were refused");
}
