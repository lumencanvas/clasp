//! A BACnet/IP device in this process for the gateway's tests, and what
//! the gateway publishes of it.

#![allow(dead_code)]

use bacnet_objects::analog::{AnalogInputObject, AnalogValueObject};
use bacnet_objects::binary::{BinaryOutputObject, BinaryValueObject};
use bacnet_objects::device_identity::{build_database_with_extra, DeviceIdentity};
use bacnet_objects::multistate::MultiStateValueObject;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::server::BACnetServer;
use bacnet_transport::bip::BipTransport;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier, Reliability};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::sync::mpsc;

pub type Device = BACnetServer<BipTransport>;

pub fn oid(ty: ObjectType, n: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ty, n).unwrap()
}

/// An air handler on `port` (0: any), and the port it took.
pub async fn serve(port: u16) -> (Device, u16) {
    let identity = DeviceIdentity::new(1001, 999).unwrap();
    let c = EngineeringUnits::DEGREES_CELSIUS;
    let mut supply = AnalogInputObject::new(1, "supply-temp", c).unwrap();
    supply.set_present_value(13.5);
    let mut spare = AnalogInputObject::new(3, "spare", c).unwrap();
    spare.set_present_value(1.0);
    let _ = spare.write_property(
        PropertyIdentifier::OUT_OF_SERVICE,
        None,
        PropertyValue::Boolean(true),
        None,
    );
    let mut outdoor = AnalogInputObject::new(4, "outdoor-temp", c).unwrap();
    outdoor.set_present_value(-40.0);
    let mut setpoint = AnalogValueObject::new(1, "zone-setpoint", c).unwrap();
    setpoint.set_relinquish_default(21.5).unwrap();
    setpoint.set_min_pres_value(10.0);
    setpoint.set_max_pres_value(30.0);
    let objects: Vec<Box<dyn BACnetObject>> = vec![
        Box::new(supply),
        Box::new(spare),
        Box::new(outdoor),
        Box::new(setpoint),
        Box::new(BinaryOutputObject::new(1, "fan-run").unwrap()),
        Box::new(BinaryValueObject::new(1, "occupied").unwrap()),
        Box::new(MultiStateValueObject::new(1, "mode", 3).unwrap()),
    ];
    let db = build_database_with_extra(&identity, objects).unwrap();
    let device = BACnetServer::generic_builder()
        .device(identity)
        .database(db)
        .transport(BipTransport::new(
            Ipv4Addr::LOCALHOST,
            port,
            Ipv4Addr::LOCALHOST,
        ))
        .build()
        .await
        .unwrap();
    device
        .set_reliability_local(&oid(ObjectType::ANALOG_INPUT, 4), Reliability::OPEN_LOOP)
        .await
        .unwrap();
    let mac = device.local_mac().to_vec();
    let port = u16::from_be_bytes([mac[4], mac[5]]);
    (device, port)
}

pub async fn value(device: &Device, object: ObjectIdentifier) -> PropertyValue {
    device
        .read_local(&object, PropertyIdentifier::PRESENT_VALUE, None)
        .await
        .unwrap()
}

pub struct Seen {
    pub events: mpsc::Receiver<BridgeEvent>,
    pub values: HashMap<String, Value>,
    pub errors: Vec<String>,
}

impl Seen {
    pub async fn until(&mut self, check: impl Fn(&Seen) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !check(self) {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            else {
                return false;
            };
            match event {
                BridgeEvent::ToClasp(message) => {
                    let messages = match *message {
                        Message::Bundle(bundle) => bundle.messages,
                        other => vec![other],
                    };
                    for message in messages {
                        if let Message::Set(set) = message {
                            self.values.insert(set.address, set.value);
                        }
                    }
                }
                BridgeEvent::Error(e) => self.errors.push(e),
                _ => {}
            }
        }
        true
    }

    pub fn at(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    pub fn state(&self) -> Option<&str> {
        match self.values.get("/ahu/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn quality(&self, name: &str) -> String {
        match self.at(&format!("/ahu/_quality/{name}")) {
            Some(Value::String(why)) => why.clone(),
            other => panic!("{name}: {other:?}"),
        }
    }
}

pub fn set(address: &str, value: Value) -> Message {
    Message::Set(SetMessage {
        address: address.into(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

pub fn spec(port: u16, options: serde_json::Value) -> BridgeSpec {
    BridgeSpec {
        id: "ahu".into(),
        protocol: "bacnet".into(),
        addr: format!("127.0.0.1:{port}"),
        options: Some(options),
        ..Default::default()
    }
}

pub async fn start(port: u16, options: serde_json::Value) -> (Box<dyn clasp_bridge::Bridge>, Seen) {
    let mut bridge = clasp_industrial::create_bridge(spec(port, options)).unwrap();
    let events = bridge.start().await.unwrap();
    let seen = Seen {
        events,
        values: HashMap::new(),
        errors: Vec::new(),
    };
    (bridge, seen)
}

/// A device of `n` analog values, AV1 to AVn, each holding its number, on
/// any port, with room for a subscription to each from one client.
pub async fn serve_many(n: u32) -> (Device, u16) {
    let identity = DeviceIdentity::new(1002, 999).unwrap();
    let c = EngineeringUnits::DEGREES_CELSIUS;
    let objects: Vec<Box<dyn BACnetObject>> = (1..=n)
        .map(|i| {
            let mut av = AnalogValueObject::new(i, format!("v{i}"), c).unwrap();
            av.set_relinquish_default(i as f32).unwrap();
            Box::new(av) as Box<dyn BACnetObject>
        })
        .collect();
    let db = build_database_with_extra(&identity, objects).unwrap();
    let policy = bacnet_device_core::cov::CovPolicy {
        max_subscriptions_per_peer: n as usize + 8,
        ..Default::default()
    };
    let device = BACnetServer::generic_builder()
        .device(identity)
        .database(db)
        .cov_policy(policy)
        .transport(BipTransport::new(
            Ipv4Addr::LOCALHOST,
            0,
            Ipv4Addr::LOCALHOST,
        ))
        .build()
        .await
        .unwrap();
    let mac = device.local_mac().to_vec();
    let port = u16::from_be_bytes([mac[4], mac[5]]);
    (device, port)
}
