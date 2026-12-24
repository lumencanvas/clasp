//! A GET ends with its own reply. A router whose WELCOME lists `getid`
//! echoes each GET's id, so a SNAPSHOT sent for another reason (after
//! WELCOME, after a SUBSCRIBE), which can hold a value older than one the
//! client has written since, does not answer it. Against a router without
//! `getid` a GET carries no id and ends with the next snapshot entry for its
//! address, as in 4.5.

use clasp_client::Clasp;
use clasp_core::{
    codec, ErrorMessage, GetMessage, Message, ParamValue, SnapshotMessage, Value, WelcomeMessage,
    PROTOCOL_VERSION,
};
use clasp_transport::websocket::{WebSocketReceiver, WebSocketSender};
use clasp_transport::{
    TransportEvent, TransportReceiver, TransportSender, TransportServer, WebSocketServer,
};
use std::time::Duration;
use tokio::sync::mpsc;

/// What a scripted server does with a GET: the messages to send back, or
/// `None` to hang up instead.
type Script = fn(&GetMessage) -> Option<Vec<Message>>;

fn welcome(features: &[&str]) -> Message {
    Message::Welcome(WelcomeMessage {
        version: PROTOCOL_VERSION,
        session: "scripted".to_string(),
        name: "scripted".to_string(),
        features: features.iter().map(|f| f.to_string()).collect(),
        time: clasp_core::time::now(),
        token: None,
    })
}

fn snapshot(value: i64, correlation_id: Option<u32>) -> Message {
    Message::Snapshot(SnapshotMessage {
        params: vec![ParamValue {
            address: "/x".to_string(),
            value: Value::Int(value),
            revision: value as u64,
            writer: None,
            timestamp: None,
        }],
        correlation_id,
    })
}

async fn send(sender: &WebSocketSender, message: &Message) {
    sender.send(codec::encode(message).unwrap()).await.unwrap();
}

/// Serve one connection: WELCOME with `features`, then each GET as
/// `script` says. Returns whether the connection is still open.
async fn serve(
    sender: WebSocketSender,
    mut receiver: WebSocketReceiver,
    features: &[&str],
    script: Script,
    gets: &mpsc::UnboundedSender<GetMessage>,
) {
    while let Some(event) = receiver.recv().await {
        let TransportEvent::Data(data) = event else {
            continue;
        };
        match codec::decode(&data).unwrap().0 {
            Message::Hello(_) => send(&sender, &welcome(features)).await,
            Message::Get(get) => {
                let _ = gets.send(get.clone());
                match script(&get) {
                    Some(replies) => {
                        for reply in &replies {
                            send(&sender, reply).await;
                        }
                    }
                    None => {
                        let _ = sender.close().await;
                        return;
                    }
                }
            }
            _ => {}
        }
    }
}

/// A server whose every connection WELCOMEs with `features` and answers
/// GETs with `script`; the first connection with `first` instead, if given.
async fn scripted(
    features: &'static [&'static str],
    first: Option<Script>,
    script: Script,
) -> (String, mpsc::UnboundedReceiver<GetMessage>) {
    let mut server = WebSocketServer::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", server.local_addr().unwrap());
    let (gets, seen) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut first = first;
        while let Ok((sender, receiver, _)) = server.accept().await {
            let script = first.take().unwrap_or(script);
            let gets = gets.clone();
            tokio::spawn(async move { serve(sender, receiver, features, script, &gets).await });
        }
    });
    (url, seen)
}

/// A stale snapshot of /x = 1 crosses the GET, then the reply with /x = 2.
fn stale_then_reply(get: &GetMessage) -> Option<Vec<Message>> {
    Some(vec![snapshot(1, None), snapshot(2, get.correlation_id)])
}

#[tokio::test]
async fn a_get_ignores_a_snapshot_that_is_not_its_reply() {
    let (url, mut gets) = scripted(&["param", "getid"], None, stale_then_reply).await;
    let client = Clasp::connect_to(&url).await.unwrap();
    assert_eq!(client.get("/x").await.unwrap(), Value::Int(2));
    assert!(gets.recv().await.unwrap().correlation_id.is_some());
}

#[tokio::test]
async fn without_getid_a_get_carries_no_id_and_takes_the_next_entry() {
    let (url, mut gets) = scripted(&["param"], None, stale_then_reply).await;
    let client = Clasp::connect_to(&url).await.unwrap();
    assert_eq!(client.get("/x").await.unwrap(), Value::Int(1));
    assert_eq!(gets.recv().await.unwrap().correlation_id, None);
}

#[tokio::test]
async fn concurrent_gets_of_one_address_each_get_their_reply() {
    // The reply's value is the GET's id, so each GET can check its own.
    fn echo_id(get: &GetMessage) -> Option<Vec<Message>> {
        let id = get.correlation_id.unwrap();
        Some(vec![snapshot(id as i64, Some(id))])
    }
    let (url, _gets) = scripted(&["param", "getid"], None, echo_id).await;
    let client = Clasp::connect_to(&url).await.unwrap();
    let (a, b, c) = tokio::join!(client.get("/x"), client.get("/x"), client.get("/x"));
    let mut values: Vec<Value> = vec![a.unwrap(), b.unwrap(), c.unwrap()];
    values.dedup();
    assert_eq!(values.len(), 3, "{values:?}");
}

#[tokio::test]
async fn a_refused_get_fails_at_once() {
    fn refuse(get: &GetMessage) -> Option<Vec<Message>> {
        Some(vec![Message::Error(ErrorMessage {
            code: 301,
            message: "Insufficient scope for read operation".to_string(),
            address: Some(get.address.clone()),
            correlation_id: get.correlation_id,
        })])
    }
    let (url, _gets) = scripted(&["param", "getid"], None, refuse).await;
    let client = Clasp::connect_to(&url).await.unwrap();
    let started = std::time::Instant::now();
    let err = client.get("/x").await.unwrap_err().to_string();
    assert!(err.contains("refused (301)"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn a_get_waiting_when_the_connection_drops_is_asked_again() {
    fn hang_up(_: &GetMessage) -> Option<Vec<Message>> {
        None
    }
    fn reply(get: &GetMessage) -> Option<Vec<Message>> {
        Some(vec![snapshot(3, get.correlation_id)])
    }
    let (url, mut gets) = scripted(&["param", "getid"], Some(hang_up), reply).await;
    let client = std::sync::Arc::new(
        Clasp::builder(&url)
            .reconnect_interval(50)
            .connect()
            .await
            .unwrap(),
    );
    client.start_reconnect_loop();
    assert_eq!(client.get("/x").await.unwrap(), Value::Int(3));
    let first = gets.recv().await.unwrap().correlation_id;
    let again = gets.recv().await.unwrap().correlation_id;
    assert_eq!(first, again, "asked again under the same id");
}
