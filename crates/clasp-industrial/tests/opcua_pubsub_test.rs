//! The OPC UA PubSub gateway against publishers in this process: UADP over
//! UDP (metadata asked for and answered, RawData by given metadata, a
//! writer that goes quiet, writes refused), and JSON and UADP over the
//! test broker.

#![cfg(feature = "opcua-pubsub")]

mod broker;
mod profiles_support;

use broker::Broker;
use clasp_bridge::{Bridge, BridgeEvent, BridgeSpec};
use clasp_core::Value;
use opcua_pubsub::{
    raw_fields, Body, BuiltinType, DataSetMessage, DataSetMetaData, DataValue, DiscoveryResponse,
    FieldEncoding, FieldMetaData, Fields, NetworkMessage, PublisherId, StatusCode, Variant,
};
use profiles_support::{set, text, Seen};
use rumqttc::{AsyncClient, MqttOptions, QoS};
use serde_json::{json, Value as Json};
use std::net::UdpSocket;
use std::time::Duration;
use tokio::sync::mpsc;

fn metadata() -> DataSetMetaData {
    let mut name = FieldMetaData::scalar("Name", BuiltinType::String);
    name.max_string_length = 12;
    DataSetMetaData {
        name: "Boiler".into(),
        fields: vec![
            FieldMetaData::scalar("Counter", BuiltinType::UInt32),
            FieldMetaData::scalar("Temperature", BuiltinType::Double),
            name,
        ],
        ..DataSetMetaData::default()
    }
}

fn values(n: u32) -> Vec<Variant> {
    vec![
        Variant::UInt32(n),
        Variant::Double(60.0 + f64::from(n)),
        Variant::String("Plant room".into()),
    ]
}

fn frame(n: u32, raw: bool) -> Vec<u8> {
    let mut set = DataSetMessage::key_frame(62541, values(n));
    set.sequence = Some(n as u16);
    if raw {
        set.encoding = FieldEncoding::RawData;
        set.fields = Fields::Raw(raw_fields(&values(n), &metadata()).unwrap());
    }
    NetworkMessage::data(PublisherId::UInt16(2234), 100, vec![set])
        .encode()
        .unwrap()
}

fn announcement() -> Vec<u8> {
    NetworkMessage {
        body: Body::DiscoveryResponse(DiscoveryResponse::MetaData {
            sequence: 1,
            writer_id: 62541,
            metadata: Box::new(metadata()),
            status: StatusCode::GOOD,
        }),
        group: None,
        payload_header: false,
        ..NetworkMessage::data(PublisherId::UInt16(2234), 100, vec![])
    }
    .encode()
    .unwrap()
}

fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn gateway(addr: String, options: Json) -> (Box<dyn Bridge>, mpsc::Receiver<BridgeEvent>) {
    let mut gateway = clasp_industrial::create_bridge(BridgeSpec {
        id: "test".into(),
        protocol: "opcua-pubsub".into(),
        addr,
        options: Some(options),
        ..Default::default()
    })
    .unwrap();
    let events = gateway.start().await.unwrap();
    (gateway, events)
}

/// A publisher on UDP: sends a frame every 100 ms until told to stop, and
/// answers a metadata request when `answers`.
fn publish(to: u16, raw: bool, answers: bool) -> std::sync::mpsc::Sender<()> {
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut buf = [0u8; 2048];
        for n in 0u32.. {
            if stopped.try_recv().is_ok() {
                return;
            }
            let _ = socket.send_to(&frame(n, raw), ("127.0.0.1", to));
            if let Ok((len, from)) = socket.recv_from(&mut buf) {
                if let Ok(m) = NetworkMessage::decode(&buf[..len]) {
                    if answers && matches!(m.body, Body::DiscoveryRequest(_)) {
                        let _ = socket.send_to(&announcement(), from);
                    }
                }
            }
        }
    });
    stop
}

#[tokio::test(flavor = "multi_thread")]
async fn udp_metadata_is_asked_for_and_names_the_fields() {
    let port = free_port();
    let (mut gw, events) = gateway(
        format!("opc.udp://127.0.0.1:{port}"),
        json!({"namespace": "/ps"}),
    )
    .await;
    let mut seen = Seen::new(events, "/ps");
    let stop = publish(port, false, true);
    seen.until("named fields", |s| {
        s.get("/ps/2234/Boiler/Temperature").is_some()
    })
    .await;
    assert!(
        !seen.values.keys().any(|a| a.contains("field0")),
        "the fields were not put by number first: {:?}",
        seen.values.keys()
    );
    assert_eq!(seen.get("/ps/2234/Boiler/Name"), Some(&text("Plant room")));
    let temp = seen
        .announced("/ps/2234/Boiler/Temperature")
        .expect("announced");
    assert_eq!(temp.datatype.as_deref(), Some("f64"));
    assert_eq!(temp.access.as_deref(), Some("r"));
    seen.until("status", |s| s.status("datasets") == Some(Value::Int(1)))
        .await;
    assert_eq!(seen.status("state"), Some(text("up")));
    assert_eq!(seen.status("publishers"), Some(Value::Int(1)));

    // A write is refused and the value put back.
    gw.send(set("/ps/2234/Boiler/Counter", Value::Int(0)))
        .await
        .unwrap();
    seen.until("refusal", |s| {
        s.last_write("ok") == Some(Value::Bool(false))
    })
    .await;

    // Quiet: in doubt after a second, as it sent every 100 ms.
    stop.send(()).unwrap();
    seen.until("doubt", |s| s.quality("2234/Boiler/Temperature").is_some())
        .await;
    let quality = seen.quality("2234/Boiler/Temperature").cloned();
    assert!(
        matches!(&quality, Some(Value::String(q)) if q.starts_with("uncertain: nothing heard")),
        "{quality:?}"
    );
    gw.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn udp_raw_data_by_given_metadata() {
    let port = free_port();
    let fields = json!([
        {"name": "Counter", "type": "UInt32"},
        {"name": "Temperature", "type": "Double", "unit": "°C"},
        {"name": "Name", "type": "String", "max_length": 12}
    ]);
    let (mut gw, events) = gateway(
        format!("127.0.0.1:{port}"),
        json!({"namespace": "/ps", "discovery": false,
               "datasets": [{"publisher": 2234, "writer": 62541, "name": "Boiler", "fields": fields}]}),
    )
    .await;
    let mut seen = Seen::new(events, "/ps");
    let stop = publish(port, true, false);
    seen.until("raw values", |s| {
        s.get("/ps/2234/Boiler/Name") == Some(&text("Plant room"))
    })
    .await;
    let temp = seen
        .announced("/ps/2234/Boiler/Temperature")
        .expect("announced");
    assert_eq!(
        temp.meta.as_ref().and_then(|m| m.unit.as_deref()),
        Some("°C")
    );
    stop.send(()).unwrap();
    gw.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn udp_raw_data_without_metadata_waits() {
    let port = free_port();
    let (mut gw, events) = gateway(
        format!("opc.udp://127.0.0.1:{port}"),
        json!({"namespace": "/ps", "discovery": false}),
    )
    .await;
    let mut seen = Seen::new(events, "/ps");
    let stop = publish(port, true, false);
    seen.until("waiting", |s| s.status("waiting") == Some(Value::Int(1)))
        .await;
    assert!(!seen.values.keys().any(|a| a.starts_with("/ps/2234")));
    stop.send(()).unwrap();
    gw.stop().await.unwrap();
}

async fn peer(port: u16) -> AsyncClient {
    let (client, mut events) =
        AsyncClient::new(MqttOptions::new("publisher", "127.0.0.1", port), 64);
    tokio::spawn(async move { while events.poll().await.is_ok() {} });
    client
}

#[tokio::test(flavor = "multi_thread")]
async fn json_and_uadp_from_a_broker() {
    let broker = Broker::start("127.0.0.1:0").await;
    let (mut gw, events) = gateway(
        format!("mqtt://127.0.0.1:{}", broker.port),
        json!({"namespace": "/ps"}),
    )
    .await;
    let mut seen = Seen::new(events, "/ps");
    seen.until("up", |s| s.status("state") == Some(text("up")))
        .await;
    let client = peer(broker.port).await;
    let metadata = json!({
        "MessageId": "m1", "MessageType": "ua-metadata", "PublisherId": "edge-1", "DataSetWriterId": 7,
        "MetaData": {"Name": "Press", "Fields": [
            {"Name": "Force", "BuiltInType": 11, "ValueRank": -1, "Properties": [
                {"Key": {"Name": "EngineeringUnits"}, "Value": {"UaType": 22, "Value": {
                    "UaTypeId": "i=887", "UaBody": {"DisplayName": {"Text": "kN"}}}}}]},
            {"Name": "Running", "BuiltInType": 1}
        ]}
    });
    client
        .publish(
            "opcua/json/metadata/edge-1/g/7",
            QoS::AtLeastOnce,
            true,
            metadata.to_string(),
        )
        .await
        .unwrap();
    // Let the metadata come first, as a retained one would.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let data = json!({
        "MessageId": "d1", "MessageType": "ua-data", "PublisherId": "edge-1",
        "Messages": [{"DataSetWriterId": 7, "SequenceNumber": 1, "Payload": {
            "Force": {"Value": 12.5, "StatusCode": {"Code": 1083179008}},
            "Running": {"UaType": 1, "Value": true}
        }}]
    });
    client
        .publish(
            "opcua/json/data/edge-1/g/7",
            QoS::AtLeastOnce,
            false,
            data.to_string(),
        )
        .await
        .unwrap();
    seen.until("json values", |s| {
        s.get("/ps/edge-1/Press/Running") == Some(&Value::Bool(true))
    })
    .await;
    assert_eq!(
        seen.get("/ps/edge-1/Press/Force"),
        Some(&Value::Float(12.5))
    );
    assert_eq!(
        seen.quality("edge-1/Press/Force"),
        Some(&text("UncertainLastUsableValue"))
    );
    let force = seen.announced("/ps/edge-1/Press/Force").expect("announced");
    assert_eq!(
        force.meta.as_ref().and_then(|m| m.unit.as_deref()),
        Some("kN")
    );

    // An event, as JSON.
    let alarm = json!({"MessageType": "ua-data", "PublisherId": "edge-1", "Messages": [
        {"DataSetWriterId": 7, "MessageType": "ua-event", "Payload": {"Message": "door open"}}]});
    client
        .publish(
            "opcua/json/data/edge-1/g/7",
            QoS::AtLeastOnce,
            false,
            alarm.to_string(),
        )
        .await
        .unwrap();
    seen.until("event", |s| !s.fired.is_empty()).await;
    assert_eq!(seen.fired[0].0, "/ps/edge-1/Press");

    // UADP on the broker, DataValue fields with a bad one.
    let mut set = DataSetMessage::key_frame(9, vec![]);
    set.encoding = FieldEncoding::DataValue;
    set.fields = Fields::Values(vec![
        DataValue::of(Variant::Int16(-4)),
        DataValue {
            value: Variant::Float(1.0),
            status: Some(StatusCode(0x808C_0000)),
            ..DataValue::default()
        },
    ]);
    let bytes = NetworkMessage::data(PublisherId::UInt32(77), 1, vec![set])
        .encode()
        .unwrap();
    client
        .publish("opcua/uadp/data/77/1/9", QoS::AtLeastOnce, false, bytes)
        .await
        .unwrap();
    seen.until("uadp values", |s| {
        s.get("/ps/77/9/field0") == Some(&Value::Int(-4))
    })
    .await;
    assert_eq!(seen.quality("77/9/field1"), Some(&text("BadSensorFailure")));
    assert!(
        seen.get("/ps/77/9/field1").is_none(),
        "a bad value is not published"
    );
    seen.until("counted", |s| s.status("bad") == Some(Value::Int(1)))
        .await;
    gw.stop().await.unwrap();
    broker.stop();
}

fn listening(port: u16, options: Json) -> clasp_industrial::pubsub::Settings {
    clasp_industrial::pubsub::Settings::from_options(
        "browse",
        &format!("opc.udp://127.0.0.1:{port}"),
        &options,
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn browse_lists_publishers_then_data_sets_then_fields() {
    let port = free_port();
    let settings = listening(port, json!({"namespace": "/ps", "browse_ms": 1500}));
    let stop = publish(port, true, true);
    let top = clasp_industrial::pubsub::browse(&settings, None)
        .await
        .unwrap();
    assert_eq!(top.found.len(), 1, "{:?}", top.found);
    assert_eq!(top.found[0].source, "2234");
    assert_eq!(top.found[0].class, "folder");
    assert_eq!(top.found[0].description.as_deref(), Some("1 data set"));
    let sets = clasp_industrial::pubsub::browse(&settings, Some("2234"))
        .await
        .unwrap();
    assert_eq!(sets.found[0].source, "2234/Boiler");
    assert_eq!(sets.found[0].description.as_deref(), Some("3 fields"));
    let fields = clasp_industrial::pubsub::browse(&settings, Some("2234/Boiler"))
        .await
        .unwrap();
    let temp = fields
        .found
        .iter()
        .find(|f| f.name == "Temperature")
        .expect("Temperature");
    assert_eq!(temp.class, "variable");
    assert_eq!(temp.data_type.as_deref(), Some("f64"));
    assert!(!temp.writable);
    assert!(matches!(temp.value, Some(Value::Float(_))));
    stop.send(()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn browse_says_when_raw_data_waits_for_metadata() {
    let port = free_port();
    let settings = listening(
        port,
        json!({"namespace": "/ps", "browse_ms": 800, "discovery": false}),
    );
    let stop = publish(port, true, false);
    let said = clasp_industrial::pubsub::browse(&settings, None)
        .await
        .unwrap_err();
    assert!(
        said.contains("1 data set heard waits for its metadata"),
        "{said}"
    );
    assert!(said.contains("datasets"), "{said}");
    stop.send(()).unwrap();
}
