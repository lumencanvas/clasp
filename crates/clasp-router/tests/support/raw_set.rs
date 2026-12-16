//! One SET on a bare connection that closes after the answer, for what the
//! client does not send (a SET with an expected revision) or does not do
//! (close its connection at once).

use clasp_core::{codec, HelloMessage, Message};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

/// Send `set` on a bare connection, since the client has no SET with an
/// expected revision: `Ok` when it is acknowledged, the error code when it
/// is refused.
pub async fn raw_set(url: &str, set: &Message) -> Result<(), u16> {
    let (sender, mut receiver) = WebSocketTransport::connect(url).await.expect("connect");
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "raw".to_string(),
        features: vec![],
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    let answer = tokio::time::timeout(WAIT, async {
        loop {
            let data = match receiver.recv().await {
                Some(TransportEvent::Data(data)) => data,
                Some(_) => continue,
                None => panic!("connection closed"),
            };
            match codec::decode(&data) {
                Ok((Message::Welcome(_), _)) => {
                    sender.send(codec::encode(set).unwrap()).await.unwrap();
                }
                Ok((Message::Ack(_), _)) => break Ok(()),
                Ok((Message::Error(e), _)) => break Err(e.code),
                _ => {}
            }
        }
    })
    .await
    .expect("no answer to the SET");
    let _ = sender.close().await;
    answer
}
