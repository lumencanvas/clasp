//! A router that refuses the token: ERROR 300 (unauthorized) or 302
//! (expired) in answer to HELLO. Connecting again with the same token cannot
//! succeed, so connect fails with the code and the reconnect loop stops.

use clasp_client::{Clasp, ClientError};
use clasp_core::{codec, ErrorMessage, Message, WelcomeMessage, PROTOCOL_VERSION};
use clasp_transport::websocket::{WebSocketReceiver, WebSocketSender};
use clasp_transport::{
    TransportEvent, TransportReceiver, TransportSender, TransportServer, WebSocketServer,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Wait for the client's HELLO.
async fn read_hello(receiver: &mut WebSocketReceiver) {
    loop {
        match receiver.recv().await {
            Some(TransportEvent::Data(data)) => {
                if let Ok((Message::Hello(_), _)) = codec::decode(&data) {
                    return;
                }
            }
            Some(_) => {}
            None => panic!("client hung up before HELLO"),
        }
    }
}

async fn send(sender: &WebSocketSender, message: Message) {
    sender.send(codec::encode(&message).unwrap()).await.unwrap();
}

fn refusal(code: u16) -> Message {
    Message::Error(ErrorMessage {
        code,
        message: "token refused".to_string(),
        address: None,
        correlation_id: None,
    })
}

fn welcome() -> Message {
    Message::Welcome(WelcomeMessage {
        version: PROTOCOL_VERSION,
        session: "scripted".to_string(),
        name: "scripted".to_string(),
        features: vec![],
        time: clasp_core::time::now(),
        token: None,
    })
}

/// A server that answers every HELLO with ERROR `code` and then hangs up,
/// as a router does when it refuses a token.
async fn refusing_server(code: u16) -> String {
    let mut server = WebSocketServer::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", server.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((sender, mut receiver, _)) = server.accept().await {
            read_hello(&mut receiver).await;
            send(&sender, refusal(code)).await;
            let _ = sender.close().await;
        }
    });
    url
}

#[tokio::test]
async fn connect_fails_with_the_refusal_code() {
    for code in [300, 302] {
        let url = refusing_server(code).await;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            Clasp::builder(&url).token("bad").connect(),
        )
        .await
        .expect("connect did not end");
        match result {
            Err(ClientError::TokenRefused { code: got, message }) => {
                assert_eq!(got, code);
                assert_eq!(message, "token refused");
            }
            Err(other) => panic!("expected TokenRefused({code}), got {other}"),
            Ok(_) => panic!("connect succeeded with a refused token"),
        }
    }
}

#[tokio::test]
async fn reconnecting_stops_when_the_token_is_refused() {
    let mut server = WebSocketServer::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", server.local_addr().unwrap());
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((sender, mut receiver, _)) = server.accept().await {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            read_hello(&mut receiver).await;
            // The first connection is welcomed and then dropped, as when a
            // token is revoked; every later HELLO is refused.
            send(&sender, if n == 0 { welcome() } else { refusal(300) }).await;
            let _ = sender.close().await;
        }
    });

    let client = Arc::new(
        Clasp::builder(&url)
            .token("revoked")
            .reconnect(true)
            .reconnect_interval(10)
            .connect()
            .await
            .unwrap(),
    );
    client.start_reconnect_loop();

    // Ten attempts with a 10 ms base and 1.5x backoff take about 1.1 s.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        2,
        "the client kept reconnecting with a refused token"
    );
    assert_eq!(client.last_error().map(|e| e.code), Some(300));
    assert!(!client.is_connected());
}
