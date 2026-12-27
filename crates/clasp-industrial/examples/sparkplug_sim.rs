//! A Sparkplug B edge node to try the gateway on, with a broker of its own
//! if there is none to hand.
//!
//! ```sh
//! cargo run -p clasp-industrial --features sparkplug --example sparkplug_sim -- 127.0.0.1:1884 --broker
//! ```
//!
//! With `--broker` it runs a small MQTT 3.1.1 broker on the address and
//! connects to it; without, it connects to the broker there. The node is
//! `Plant/Line1`:
//!
//! - `Temp`, a Double swinging between 18 and 26, sent every second;
//! - `Counter`, an Int64 one more each second;
//! - `Setpoint`, a writable Int32, 500 at start;
//! - `Run`, a writable Boolean, on at start;
//!
//! and its device `Pump1`:
//!
//! - `Speed`, a Float near `Setpoint` while `Run` is on, else 0.

#[path = "../tests/broker/mod.rs"]
mod broker;

use clasp_industrial::sparkplug::mqtt;
use rumqttc::MqttOptions;
use srad_eon::simple_manager::{SimpleMetricBuilder, SimpleMetricManager};
use srad_eon::{DeviceHandle, EoNBuilder, NodeHandle};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

    let (tell, mut links) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(link) = links.recv().await {
            println!("broker: {link:?}");
        }
    });
    let options = MqttOptions::new("sparkplug-sim-line1", host, port);
    let (event_loop, client) = mqtt::connect(options, addr.clone(), tell);

    let node = SimpleMetricManager::<NodeHandle>::new();
    let temp = node
        .register_metric(SimpleMetricBuilder::new("Temp", 22.0f64))
        .unwrap();
    let counter = node
        .register_metric(SimpleMetricBuilder::new("Counter", 0i64))
        .unwrap();
    let sp = Arc::new(AtomicI32::new(500));
    let on = Arc::new(AtomicBool::new(true));
    let held = Arc::clone(&sp);
    node.register_metric(
        SimpleMetricBuilder::new("Setpoint", 500i32).with_cmd_handler(
            move |manager: SimpleMetricManager<NodeHandle>, metric, value: Option<i32>| {
                let held = Arc::clone(&held);
                async move {
                    if let Some(v) = value {
                        println!("Setpoint written: {v}");
                        held.store(v, Ordering::Relaxed);
                        let _ = manager.publish_metric(metric.update(|x| *x = v)).await;
                    }
                }
            },
        ),
    )
    .unwrap();
    let held = Arc::clone(&on);
    node.register_metric(SimpleMetricBuilder::new("Run", true).with_cmd_handler(
        move |manager: SimpleMetricManager<NodeHandle>, metric, value: Option<bool>| {
            let held = Arc::clone(&held);
            async move {
                if let Some(v) = value {
                    println!("Run written: {v}");
                    held.store(v, Ordering::Relaxed);
                    let _ = manager.publish_metric(metric.update(|x| *x = v)).await;
                }
            }
        },
    ))
    .unwrap();
    let (eon, handle) = EoNBuilder::new(event_loop, client)
        .with_group_id("Plant")
        .with_node_id("Line1")
        .with_metric_manager(node.clone())
        .build()
        .unwrap();
    let pump = SimpleMetricManager::<DeviceHandle>::new();
    let speed = pump
        .register_metric(SimpleMetricBuilder::new("Speed", 0.0f32))
        .unwrap();
    handle
        .register_device("Pump1", pump.clone())
        .unwrap()
        .enable();
    tokio::spawn(eon.run());
    println!("edge node Plant/Line1 with device Pump1 on {addr}");

    let start = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tick.tick().await;
        let t = start.elapsed().as_secs_f64();
        let temp_now = ((22.0 + 4.0 * (t / 20.0).sin()) * 10.0).round() / 10.0;
        let _ = node
            .publish_metrics(vec![
                temp.update(|x| *x = temp_now),
                counter.update(|x| *x += 1),
            ])
            .await;
        let target = if on.load(Ordering::Relaxed) {
            (sp.load(Ordering::Relaxed) as f32 + 3.0 * (t as f32 * 1.7).sin()).round()
        } else {
            0.0
        };
        let _ = pump.publish_metric(speed.update(|x| *x = target)).await;
    }
}
