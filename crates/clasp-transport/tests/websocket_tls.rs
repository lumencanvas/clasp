//! The WebSocket server over TLS (`wss://`): a client that trusts the
//! certificate exchanges messages, a plain HTTP probe still gets its 200,
//! and a client speaking plain WebSocket to the TLS port gets nothing.
//!
//! Gated here rather than with `required-features`: CI runs
//! `cargo test --workspace --test '*'`, and a named test whose features are
//! off is an error, not a skip.
#![cfg(feature = "websocket-tls")]

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

use clasp_transport::rustls;
use clasp_transport::WebSocketServer;
use clasp_transport::{TransportEvent, TransportReceiver, TransportSender, TransportServer};

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// A server config with a fresh self-signed certificate for `localhost`,
/// and that certificate as a client's only root.
fn certificate() -> (Arc<rustls::ServerConfig>, rustls::RootCertStore) {
    let signed = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert = signed.cert.der().clone();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(signed.key_pair.serialize_der().into());
    let server = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key)
        .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    (Arc::new(server), roots)
}

async fn tls_client(
    addr: std::net::SocketAddr,
    roots: rustls::RootCertStore,
) -> tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>> {
    let config = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let tcp = TcpStream::connect(addr).await.unwrap();
    let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let tls = connector.connect(name, tcp).await.expect("TLS handshake");
    let url = format!("wss://localhost:{}/", addr.port());
    let (ws, _) = tokio_tungstenite::client_async(url, tls)
        .await
        .expect("WebSocket upgrade over TLS");
    ws
}

#[tokio::test]
async fn a_client_trusting_the_certificate_talks_over_tls() {
    let (config, roots) = certificate();
    let mut server = WebSocketServer::bind("127.0.0.1:0")
        .await
        .unwrap()
        .with_tls(config);
    let addr = server.local_addr().unwrap();
    let accepted = tokio::spawn(async move { server.accept().await.unwrap() });

    let mut client = tls_client(addr, roots).await;
    let (sender, mut receiver, _) = timeout(Duration::from_secs(5), accepted)
        .await
        .expect("accepted")
        .unwrap();

    client
        .send(Message::Binary(Bytes::from_static(b"up")))
        .await
        .unwrap();
    let got = loop {
        match timeout(Duration::from_secs(5), receiver.recv())
            .await
            .unwrap()
        {
            Some(TransportEvent::Data(data)) => break data,
            Some(_) => continue,
            None => panic!("server receiver closed"),
        }
    };
    assert_eq!(&got[..], b"up");

    sender.send(Bytes::from_static(b"down")).await.unwrap();
    let reply = timeout(Duration::from_secs(5), client.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reply, Message::Binary(Bytes::from_static(b"down")));
}

#[tokio::test]
async fn a_plain_http_probe_is_answered_and_plain_websocket_is_refused() {
    let (config, _) = certificate();
    let mut server = WebSocketServer::bind("127.0.0.1:0")
        .await
        .unwrap()
        .with_tls(config);
    let addr = server.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok(conn) = server.accept().await {
            held.push(conn);
        }
    });

    let mut probe = TcpStream::connect(addr).await.unwrap();
    probe
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    let mut answer = String::new();
    timeout(Duration::from_secs(5), probe.read_to_string(&mut answer))
        .await
        .unwrap()
        .unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");

    let tcp = TcpStream::connect(addr).await.unwrap();
    let plain = timeout(
        Duration::from_secs(5),
        tokio_tungstenite::client_async(format!("ws://{addr}/"), tcp),
    )
    .await
    .expect("the server answered or closed in time");
    assert!(
        plain.is_err(),
        "a plain WebSocket upgrade succeeded on the TLS port"
    );
}
