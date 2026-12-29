//! The link's handshake, over an in-process channel.

use std::sync::Arc;
use std::time::Duration;

use clasp_core::{codec, Message, WelcomeMessage};
use clasp_transport::channel::{channel_pair, ChannelConfig};
use clasp_transport::{TransportEvent, TransportReceiver, TransportSender};
use tokio::sync::mpsc;

use super::*;
use crate::FederationConfig;

#[tokio::test]
async fn the_link_says_connected_when_the_hub_welcomes_it() {
    let ((leaf_tx, leaf_rx), (hub_tx, mut hub_rx)) = channel_pair(ChannelConfig::default());
    let (events_tx, mut events) = mpsc::channel(16);
    let link = FederationLink::new(FederationConfig::default(), Arc::new(leaf_tx), events_tx);
    tokio::spawn(link.run(Box::new(leaf_rx)));

    // The leaf says HELLO first.
    let hello = loop {
        match hub_rx.recv().await {
            Some(TransportEvent::Data(data)) => break codec::decode(&data).unwrap().0,
            Some(_) => continue,
            None => panic!("the link closed"),
        }
    };
    assert!(matches!(hello, Message::Hello(_)), "{hello:?}");

    let welcome = Message::Welcome(WelcomeMessage {
        version: 1,
        session: "hub-session".into(),
        name: "hub".into(),
        features: vec!["federation".into()],
        time: 0,
        token: None,
    });
    hub_tx.send(codec::encode(&welcome).unwrap()).await.unwrap();

    let connected = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(event) = events.recv().await {
            if let LinkEvent::Connected { router_id } = event {
                return router_id;
            }
        }
        panic!("events ended");
    })
    .await
    .expect("connected within 2 s");
    assert_eq!(connected, "hub-session");
}
