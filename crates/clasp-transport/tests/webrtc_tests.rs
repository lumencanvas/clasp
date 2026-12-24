//! Two WebRTC peers in one process connect and exchange data.
//!
//! The DTLS handshake builds a rustls certificate verifier without naming a
//! crypto provider. With QUIC's aws-lc-rs and dtls's ring both compiled in,
//! rustls cannot pick one, and that panicked unless a process default was
//! installed.
#![cfg(feature = "webrtc")]

use std::time::Duration;

use bytes::Bytes;
use clasp_transport::{WebRtcConfig, WebRtcTransport};
use tokio::sync::mpsc;

/// Host candidates only: no STUN server is needed in one process.
fn local() -> WebRtcConfig {
    WebRtcConfig {
        ice_servers: Vec::new(),
        ..Default::default()
    }
}

/// Forward `from`'s ICE candidates to `to`.
fn trickle(from: &WebRtcTransport) -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    from.on_ice_candidate(move |candidate| {
        let _ = tx.send(candidate);
    });
    rx
}

#[tokio::test]
async fn two_peers_connect_and_exchange_data() {
    let (offerer, offer) = WebRtcTransport::new_offerer_with_config(local())
        .await
        .unwrap();
    let mut from_offerer = trickle(&offerer);
    let (answerer, answer) = WebRtcTransport::new_answerer_with_config(&offer, local())
        .await
        .unwrap();
    let mut from_answerer = trickle(&answerer);
    offerer.set_remote_answer(&answer).await.unwrap();

    let (ready_tx, mut ready) = mpsc::unbounded_channel();
    offerer.on_connection_ready(move || {
        let _ = ready_tx.send(());
    });
    let (data_tx, mut data) = mpsc::unbounded_channel();
    answerer.on_data(move |bytes, reliable| {
        let _ = data_tx.send((bytes, reliable));
    });

    let connected = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            tokio::select! {
                Some(c) = from_offerer.recv() => answerer.add_ice_candidate(&c).await.unwrap(),
                Some(c) = from_answerer.recv() => offerer.add_ice_candidate(&c).await.unwrap(),
                Some(()) = ready.recv() => break,
            }
        }
    })
    .await;
    assert!(connected.is_ok(), "the reliable channel never opened");

    offerer
        .send_reliable(Bytes::from_static(b"hello"))
        .await
        .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(10), data.recv())
        .await
        .expect("no data")
        .unwrap();
    assert_eq!(got, (Bytes::from_static(b"hello"), true));
}

/// Candidates gathered before `on_ice_candidate` is set are kept for it:
/// gathering starts inside the constructor, before a caller can set one.
#[tokio::test]
async fn candidates_gathered_before_the_callback_is_set_reach_it() {
    let (offerer, _offer) = WebRtcTransport::new_offerer_with_config(local())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut candidates = trickle(&offerer);
    let first = tokio::time::timeout(Duration::from_secs(2), candidates.recv()).await;
    assert!(
        matches!(first, Ok(Some(_))),
        "the candidates gathered so far were lost"
    );
}
