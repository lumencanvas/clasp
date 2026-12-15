//! The features the client lists in its HELLO.

use clasp_client::Clasp;
use clasp_core::{codec, Message};
use clasp_transport::{TransportEvent, TransportReceiver, TransportServer, WebSocketServer};

/// The HELLO a client sends, read by a bare server that never answers it.
async fn hello_from(features: Vec<String>) -> Vec<String> {
    let mut server = WebSocketServer::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", server.local_addr().unwrap());
    let accepted = tokio::spawn(async move {
        let (_sender, mut receiver, _) = server.accept().await.unwrap();
        loop {
            match receiver.recv().await {
                Some(TransportEvent::Data(data)) => {
                    if let Message::Hello(hello) = codec::decode(&data).unwrap().0 {
                        return hello.features;
                    }
                }
                Some(_) => {}
                None => panic!("closed before HELLO"),
            }
        }
    });
    let client = Clasp::builder(&url).features(features);
    // The server never sends WELCOME, so the connect itself times out.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), client.connect()).await;
    accepted.await.unwrap()
}

#[tokio::test]
async fn hello_asks_for_no_acks_and_for_get_misses() {
    // The wire carries features as bits, so they decode in bit order.
    let features = hello_from(vec!["param".to_string()]).await;
    assert_eq!(features, vec!["param", "noack", "notfound"]);
}
