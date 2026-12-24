//! SETs on a bare connection, for what the client does not send (a SET with
//! an expected revision) or does not do (close its connection at once, or
//! report the exact error code).

#![allow(dead_code)]

use clasp_core::{codec, HelloMessage, Message};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use std::time::Duration;

type Sender = <WebSocketTransport as Transport>::Sender;
type Receiver = <WebSocketTransport as Transport>::Receiver;

const WAIT: Duration = Duration::from_secs(10);

/// One session on a bare connection: its SETs are answered in order.
pub struct RawSession {
    sender: Sender,
    receiver: Receiver,
}

impl RawSession {
    /// Connect and wait for the WELCOME.
    pub async fn open(url: &str) -> Self {
        let (sender, receiver) = WebSocketTransport::connect(url).await.expect("connect");
        let mut session = Self { sender, receiver };
        let hello = Message::Hello(HelloMessage {
            version: 2,
            name: "raw".to_string(),
            features: vec![],
            capabilities: None,
            token: None,
        });
        session.send(&hello).await;
        session
            .answer(|message| matches!(message, Message::Welcome(_)).then_some(()))
            .await;
        session
    }

    /// Send `set` (a SET or a BUNDLE): the revision the ACK gives when it is
    /// taken, the error code when it is refused.
    pub async fn set(&mut self, set: &Message) -> Result<Option<u64>, u16> {
        self.send(set).await;
        self.answer(|message| match message {
            Message::Ack(ack) => Some(Ok(ack.revision)),
            Message::Error(e) => Some(Err(e.code)),
            _ => None,
        })
        .await
    }

    pub async fn close(self) {
        let _ = self.sender.close().await;
    }

    async fn send(&self, message: &Message) {
        self.sender
            .send(codec::encode(message).unwrap())
            .await
            .unwrap();
    }

    /// The first message `pick` takes.
    async fn answer<T>(&mut self, pick: impl Fn(Message) -> Option<T>) -> T {
        tokio::time::timeout(WAIT, async {
            loop {
                let data = match self.receiver.recv().await {
                    Some(TransportEvent::Data(data)) => data,
                    Some(_) => continue,
                    None => panic!("connection closed"),
                };
                if let Ok((message, _)) = codec::decode(&data) {
                    if let Some(answer) = pick(message) {
                        return answer;
                    }
                }
            }
        })
        .await
        .expect("no answer")
    }
}

/// Send `set` on a connection of its own, closed after the answer: `Ok`
/// when it is acknowledged, the error code when it is refused.
pub async fn raw_set(url: &str, set: &Message) -> Result<(), u16> {
    let mut session = RawSession::open(url).await;
    let answer = session.set(set).await.map(|_| ());
    session.close().await;
    answer
}
