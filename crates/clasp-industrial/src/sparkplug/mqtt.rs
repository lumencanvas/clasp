//! srad's transport on rumqttc's MQTT 3.1.1 client. srad's own adapter
//! speaks MQTT 5, which some Sparkplug brokers (Ignition's MQTT
//! Distributor) do not. This one also keeps quiet while the broker is
//! away, backs off, and says why the broker cannot be used.

use async_trait::async_trait;
use rumqttc::{
    AsyncClient, Event as MqttEvent, EventLoop as MqttLoop, LastWill as MqttWill, MqttOptions,
    Outgoing, Packet, QoS, SubscribeFilter,
};
use srad_client::{
    topic_and_payload_to_event_deferred, ClientError, Event, LastWill, StatePayload,
};
use srad_types::payload::{Message as _, Payload};
use srad_types::topic::{DeviceTopic, NodeTopic, QoS as SpQoS, StateTopic, TopicFilter};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// The longest wait between tries to reach the broker.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// What the connection did, for the gateway's status.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Up,
    Down(String),
}

fn qos(q: SpQoS) -> QoS {
    match q {
        SpQoS::AtMostOnce => QoS::AtMostOnce,
        SpQoS::AtLeastOnce => QoS::AtLeastOnce,
    }
}

/// A connection to the broker as srad's client and event loop.
pub fn connect(
    options: MqttOptions,
    broker: String,
    tell: UnboundedSender<Link>,
) -> (Loop, Client) {
    let mut options = options;
    // Sparkplug sessions start clean.
    options.set_clean_session(true);
    let (client, inner) = AsyncClient::new(options, 256);
    (
        Loop {
            inner,
            broker,
            tell,
            connected: false,
            wait: Duration::from_secs(1),
            told: None,
        },
        Client { client },
    )
}

/// srad's client: publishes and subscribes through rumqttc.
#[derive(Clone)]
pub struct Client {
    client: AsyncClient,
}

impl Client {
    async fn publish(
        &self,
        topic: String,
        q: SpQoS,
        retain: bool,
        payload: Vec<u8>,
    ) -> Result<(), ClientError> {
        self.client
            .publish(topic, qos(q), retain, payload)
            .await
            .map_err(ClientError::new)
    }

    fn try_publish(
        &self,
        topic: String,
        q: SpQoS,
        retain: bool,
        payload: Vec<u8>,
    ) -> Result<(), ClientError> {
        self.client
            .try_publish(topic, qos(q), retain, payload)
            .map_err(ClientError::new)
    }
}

#[async_trait]
impl srad_client::Client for Client {
    async fn disconnect(&self) -> Result<(), ClientError> {
        self.client.disconnect().await.map_err(ClientError::new)
    }

    async fn publish_state_message(
        &self,
        topic: StateTopic,
        payload: StatePayload,
    ) -> Result<(), ClientError> {
        let (q, retain) = payload.get_publish_quality_retain();
        self.publish(topic.topic, q, retain, payload.into()).await
    }

    async fn try_publish_state_message(
        &self,
        topic: StateTopic,
        payload: StatePayload,
    ) -> Result<(), ClientError> {
        let (q, retain) = payload.get_publish_quality_retain();
        self.try_publish(topic.topic, q, retain, payload.into())
    }

    async fn publish_node_message(
        &self,
        topic: NodeTopic,
        payload: Payload,
    ) -> Result<(), ClientError> {
        let (q, retain) = topic.get_publish_quality_retain();
        self.publish(topic.topic, q, retain, payload.encode_to_vec())
            .await
    }

    async fn try_publish_node_message(
        &self,
        topic: NodeTopic,
        payload: Payload,
    ) -> Result<(), ClientError> {
        let (q, retain) = topic.get_publish_quality_retain();
        self.try_publish(topic.topic, q, retain, payload.encode_to_vec())
    }

    async fn publish_device_message(
        &self,
        topic: DeviceTopic,
        payload: Payload,
    ) -> Result<(), ClientError> {
        let (q, retain) = topic.get_publish_quality_retain();
        self.publish(topic.topic, q, retain, payload.encode_to_vec())
            .await
    }

    async fn try_publish_device_message(
        &self,
        topic: DeviceTopic,
        payload: Payload,
    ) -> Result<(), ClientError> {
        let (q, retain) = topic.get_publish_quality_retain();
        self.try_publish(topic.topic, q, retain, payload.encode_to_vec())
    }

    async fn subscribe_many(&self, topics: Vec<TopicFilter>) -> Result<(), ClientError> {
        let filters = topics
            .into_iter()
            .map(|t| SubscribeFilter::new(t.topic.into(), qos(t.qos)))
            .collect::<Vec<_>>();
        self.client
            .subscribe_many(filters)
            .await
            .map_err(ClientError::new)
    }
}

/// srad's event loop: rumqttc's, reconnecting with a growing wait.
pub struct Loop {
    inner: MqttLoop,
    broker: String,
    tell: UnboundedSender<Link>,
    connected: bool,
    wait: Duration,
    told: Option<Link>,
}

impl Loop {
    fn tell(&mut self, link: Link) {
        if self.told.as_ref() != Some(&link) {
            self.told = Some(link.clone());
            let _ = self.tell.send(link);
        }
    }
}

#[async_trait]
impl srad_client::EventLoop for Loop {
    async fn poll(&mut self) -> Event {
        loop {
            match self.inner.poll().await {
                Ok(MqttEvent::Incoming(Packet::ConnAck(_))) => {
                    self.connected = true;
                    self.wait = Duration::from_secs(1);
                    self.tell(Link::Up);
                    return Event::Online;
                }
                Ok(MqttEvent::Incoming(Packet::Publish(publish))) => {
                    return topic_and_payload_to_event_deferred(publish.topic, publish.payload);
                }
                Ok(MqttEvent::Incoming(Packet::Disconnect))
                | Ok(MqttEvent::Outgoing(Outgoing::Disconnect)) => {
                    if std::mem::take(&mut self.connected) {
                        return Event::Offline;
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    let why = clasp_bridge::mqtt::broker_problem(&self.broker, &error);
                    self.tell(Link::Down(why));
                    if std::mem::take(&mut self.connected) {
                        return Event::Offline;
                    }
                    tokio::time::sleep(self.wait).await;
                    self.wait = (self.wait * 2).min(MOST_WAIT);
                }
            }
        }
    }

    fn set_last_will(&mut self, will: LastWill) {
        self.inner.mqtt_options.set_last_will(MqttWill::new(
            will.topic,
            will.payload,
            qos(will.qos),
            will.retain,
        ));
    }
}
