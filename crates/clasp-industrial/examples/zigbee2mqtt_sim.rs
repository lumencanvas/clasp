//! A Zigbee2MQTT to try the gateway on, with a broker of its own if there
//! is none to hand.
//!
//! ```sh
//! cargo run -p clasp-industrial --features mqtt-profiles --example zigbee2mqtt_sim -- 127.0.0.1:1885 --broker
//! ```
//!
//! With `--broker` it runs a small MQTT 3.1.1 broker on the address and
//! connects to it; without, it connects to the broker there. It says what
//! Zigbee2MQTT says under `zigbee2mqtt/`: that it is online, its device
//! list, and the states of
//!
//! - `kitchen/bulb`, a dimmable bulb: `state` (ON or OFF), `brightness`
//!   (0 to 254) and `color_temp` (153 to 500 mireds), set through `/set`;
//! - `hall/sensor`, on a battery: `temperature` swinging between 19 and 23
//!   C and `humidity`, every 2 seconds;
//! - `desk/button`: an `action` of `single`, every 7 seconds.
//!
//! Ctrl-C leaves its last will, `offline`, on the broker.

#[path = "../tests/broker/mod.rs"]
mod broker;

use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};
use serde_json::{json, Map, Value};
use std::time::Duration;

const BASE: &str = "zigbee2mqtt";

fn devices() -> Value {
    let binary = |name: &str| {
        json!({"type": "binary", "name": name, "property": name, "access": 7,
               "value_on": "ON", "value_off": "OFF", "value_toggle": "TOGGLE"})
    };
    let numeric = |name: &str, access: u8, unit: &str, range: Option<(i64, i64)>| {
        let mut e = json!({"type": "numeric", "name": name, "property": name,
                           "access": access, "unit": unit});
        if let Some((min, max)) = range {
            e["value_min"] = json!(min);
            e["value_max"] = json!(max);
        }
        e
    };
    json!([
        {"ieee_address": "0x0000000000000000", "type": "Coordinator",
         "friendly_name": "Coordinator", "definition": null},
        {"ieee_address": "0x00158d0001a2b3c4", "type": "Router", "friendly_name": "kitchen/bulb",
         "power_source": "Mains (single phase)",
         "definition": {"model": "LED1545G12", "vendor": "IKEA", "exposes": [
            {"type": "light", "features": [
                binary("state"),
                numeric("brightness", 7, "", Some((0, 254))),
                numeric("color_temp", 7, "mired", Some((153, 500)))]},
            numeric("linkquality", 1, "lqi", Some((0, 255)))]}},
        {"ieee_address": "0x00158d0001a2b3c5", "type": "EndDevice", "friendly_name": "hall/sensor",
         "power_source": "Battery",
         "definition": {"model": "WSDCGQ11LM", "vendor": "Aqara", "exposes": [
            numeric("temperature", 1, "°C", None),
            numeric("humidity", 1, "%", None),
            numeric("battery", 1, "%", Some((0, 100)))]}},
        {"ieee_address": "0x00158d0001a2b3c6", "type": "EndDevice", "friendly_name": "desk/button",
         "power_source": "Battery",
         "definition": {"model": "WXKG11LM", "vendor": "Aqara", "exposes": [
            {"type": "enum", "name": "action", "property": "action", "access": 1,
             "values": ["single", "double", "hold"]}]}}
    ])
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:1883".into());
    let with_broker = args.any(|a| a == "--broker");
    let _broker = if with_broker {
        let broker = broker::Broker::start(&addr).await;
        println!("broker on {addr}");
        Some(broker)
    } else {
        None
    };
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let port: u16 = port.parse().expect("a port");

    let mut options = MqttOptions::new("zigbee2mqtt-sim", host, port);
    options.set_max_packet_size(1 << 20, 1 << 20);
    options.set_last_will(LastWill::new(
        format!("{BASE}/bridge/state"),
        r#"{"state":"offline"}"#,
        QoS::AtLeastOnce,
        true,
    ));
    let (client, mut events) = AsyncClient::new(options, 64);
    client
        .subscribe(format!("{BASE}/#"), QoS::AtLeastOnce)
        .await
        .unwrap();
    let say = |topic: String, body: Value| {
        let client = client.clone();
        async move {
            let _ = client
                .publish(topic, QoS::AtLeastOnce, true, body.to_string())
                .await;
        }
    };
    say(format!("{BASE}/bridge/state"), json!({"state": "online"})).await;
    say(format!("{BASE}/bridge/devices"), devices()).await;
    say(format!("{BASE}/bridge/groups"), json!([])).await;
    let mut bulb = json!({"state": "ON", "brightness": 180, "color_temp": 370, "linkquality": 120});
    say(format!("{BASE}/kitchen/bulb"), bulb.clone()).await;
    for name in ["kitchen/bulb", "hall/sensor", "desk/button"] {
        say(
            format!("{BASE}/{name}/availability"),
            json!({"state": "online"}),
        )
        .await;
    }

    let mut sensor = tokio::time::interval(Duration::from_secs(2));
    let mut button = tokio::time::interval(Duration::from_secs(7));
    button.tick().await;
    let mut t = 0.0f64;
    loop {
        tokio::select! {
            _ = sensor.tick() => {
                t += 0.2;
                let temp = (21.0 + 2.0 * t.sin()) * 10.0;
                let body = json!({"temperature": temp.round() / 10.0,
                                  "humidity": 45 + (t.cos() * 5.0) as i64, "battery": 91});
                say(format!("{BASE}/hall/sensor"), body).await;
            }
            _ = button.tick() => {
                // Zigbee2MQTT sends an action once, never kept.
                let _ = client
                    .publish(format!("{BASE}/desk/button"), QoS::AtMostOnce, false,
                             json!({"action": "single"}).to_string())
                    .await;
            }
            event = events.poll() => match event {
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    let topic = p.topic.strip_prefix(&format!("{BASE}/")).unwrap_or("");
                    if topic == "kitchen/bulb/set" {
                        let Ok(Value::Object(change)) = serde_json::from_slice::<Value>(&p.payload) else {
                            println!("not a JSON object on {}", p.topic);
                            continue;
                        };
                        println!("set kitchen/bulb: {}", Value::Object(change.clone()));
                        apply(&mut bulb, change);
                        say(format!("{BASE}/kitchen/bulb"), bulb.clone()).await;
                    } else if topic == "kitchen/bulb/get" {
                        say(format!("{BASE}/kitchen/bulb"), bulb.clone()).await;
                    } else if topic.ends_with("/set") {
                        println!("{} has nothing to set", p.topic);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    println!("broker: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            },
            _ = tokio::signal::ctrl_c() => break,
        }
    }
}

/// A `/set` on the bulb, as the bulb would take it.
fn apply(bulb: &mut Value, change: Map<String, Value>) {
    for (key, value) in change {
        let value = match (key.as_str(), &value) {
            ("state", Value::String(s)) if s.eq_ignore_ascii_case("toggle") => {
                let on = bulb["state"] == "ON";
                json!(if on { "OFF" } else { "ON" })
            }
            ("state", Value::String(s)) => json!(s.to_ascii_uppercase()),
            ("brightness", v) => json!(v.as_f64().unwrap_or(0.0).clamp(0.0, 254.0) as i64),
            ("color_temp", v) => json!(v.as_f64().unwrap_or(370.0).clamp(153.0, 500.0) as i64),
            _ => continue,
        };
        bulb[key] = value;
    }
}
