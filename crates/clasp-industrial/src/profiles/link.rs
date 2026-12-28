//! The connection to the broker: rumqttc's MQTT 3.1.1 client, reconnecting
//! with a growing wait and saying why the broker cannot be used.

use bytes::Bytes;
use rumqttc::{AsyncClient, Event, MqttOptions, Outgoing, Packet};
use std::time::Duration;
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;

/// The longest wait between tries to reach the broker.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// What the connection did.
#[derive(Debug)]
pub enum Incoming {
    Up,
    Down(String),
    Message(String, Bytes),
}

/// A client on the broker, the messages it takes, and the task that keeps
/// it connected.
pub fn open(
    mut options: MqttOptions,
    broker: String,
) -> (AsyncClient, UnboundedReceiver<Incoming>, JoinHandle<()>) {
    // A clean session each time: a profile subscribes again on each
    // connection, and nothing is owed from before.
    options.set_clean_session(true);
    let (client, mut events) = AsyncClient::new(options, 256);
    let (tell, incoming) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let mut wait = Duration::from_secs(1);
        let mut told: Option<String> = None;
        loop {
            let said = match events.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    wait = Duration::from_secs(1);
                    told = None;
                    Some(Incoming::Up)
                }
                Ok(Event::Incoming(Packet::Publish(publish))) => {
                    Some(Incoming::Message(publish.topic, publish.payload))
                }
                // The gateway is stopping.
                Ok(Event::Outgoing(Outgoing::Disconnect)) => return,
                Ok(_) => None,
                Err(error) => {
                    let why = clasp_bridge::mqtt::broker_problem(&broker, &error);
                    let said = (told.as_ref() != Some(&why)).then(|| {
                        told = Some(why.clone());
                        Incoming::Down(why)
                    });
                    if let Some(said) = said {
                        if tell.send(said).is_err() {
                            return;
                        }
                    }
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(MOST_WAIT);
                    None
                }
            };
            if let Some(said) = said {
                if tell.send(said).is_err() {
                    return;
                }
            }
        }
    });
    (client, incoming, task)
}
