//! The MTConnect gateway streaming from an agent in this process: each
//! change on one request, an agent that does not stream asked instead, an
//! overrun read from the current state, a restart streamed again, a
//! restart behind where the gateway was, and an interval longer than the
//! heartbeat.

#![cfg(feature = "mtconnect")]

mod mtconnect_support;

use clasp_bridge::{Bridge, BridgeSpec};
use clasp_core::Value;
use mtconnect::server::Agent;
use mtconnect::{Category, DataItem};
use mtconnect_support::{machine, Seen};
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;

async fn gateway(agent: &Agent, stream: bool) -> (Box<dyn Bridge>, Seen) {
    every(agent, stream, 100).await
}

async fn every(agent: &Agent, stream: bool, interval_ms: u64) -> (Box<dyn Bridge>, Seen) {
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "shop".into(),
        protocol: "mtconnect".into(),
        addr: agent.local_addr().to_string(),
        options: Some(json!({
            "namespace": "/shop",
            "interval_ms": interval_ms,
            "timeout_ms": 500,
            "stream": stream,
        })),
        ..Default::default()
    })
    .unwrap();
    let events = bridge.start().await.unwrap();
    let mut seen = Seen {
        events,
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/Xact").is_some() && s.state() == Some("up"))
            .await
    );
    (bridge, seen)
}

#[tokio::test]
async fn a_streaming_agent_sends_every_change_on_one_request() {
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
        .await
        .unwrap();
    let (mut bridge, mut seen) = gateway(&agent, true).await;
    let asked = agent.requests();
    for i in 1..=8 {
        agent.set("Xabs", &format!("{i}.5"));
        let want = Value::Float(i as f64 + 0.5);
        assert!(
            seen.until(|s| s.at("/shop/VMC_3/Xact") == Some(&want))
                .await,
            "{i}: {:?}",
            seen.values
        );
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    // Asked a second and more apart at 100 ms would be ten requests.
    assert!(
        agent.requests() <= asked + 1,
        "{} requests after {asked}",
        agent.requests()
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn an_agent_that_does_not_stream_is_asked_every_interval() {
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
        .await
        .unwrap();
    agent.serve_streams(false);
    let (mut bridge, mut seen) = gateway(&agent, true).await;
    for i in 1..=3 {
        agent.set("Xabs", &format!("{i}.25"));
        let want = Value::Float(i as f64 + 0.25);
        assert!(
            seen.until(|s| s.at("/shop/VMC_3/Xact") == Some(&want))
                .await
        );
    }
    assert_eq!(seen.state(), Some("up"));
    let asked = agent.requests();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(agent.requests() >= asked + 3, "asked {}", agent.requests());
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn an_overrun_reads_the_current_state_and_streams_on() {
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
        .await
        .unwrap();
    agent.set_capacity(8);
    let (mut bridge, mut seen) = gateway(&agent, true).await;
    // More than the agent holds, between two looks of the stream.
    for i in 0..40 {
        agent.set("temp", &i.to_string());
    }
    agent.set("Xabs", "77.5");
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/Xact") == Some(&Value::Float(77.5))
            && s.at("/shop/VMC_3/temp") == Some(&Value::Float(39.0)))
            .await,
        "{:?}",
        seen.values
    );
    agent.set("Xabs", "78.5");
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/Xact") == Some(&Value::Float(78.5)))
            .await
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_restarted_agent_is_read_again_and_streamed() {
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
        .await
        .unwrap();
    let addr = agent.local_addr();
    let (mut bridge, mut seen) = gateway(&agent, true).await;
    drop(agent);
    assert!(seen.until(|s| s.state() == Some("down")).await);
    let agent = Agent::bind(&addr.to_string(), 2, vec![machine()])
        .await
        .unwrap();
    agent.set("Xabs", "5.5");
    assert!(
        seen.until(
            |s| s.state() == Some("up") && s.at("/shop/VMC_3/Xact") == Some(&Value::Float(5.5))
        )
        .await,
        "{:?}",
        seen.values
    );
    let asked = agent.requests();
    agent.set("Xabs", "6.5");
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/Xact") == Some(&Value::Float(6.5)))
            .await
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(agent.requests() <= asked + 1, "{}", agent.requests());
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_restart_behind_where_the_gateway_was_reads_the_probe_again() {
    for stream in [false, true] {
        let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
            .await
            .unwrap();
        let addr = agent.local_addr();
        let (mut bridge, mut seen) = gateway(&agent, stream).await;
        // Well past where a new agent starts.
        for i in 0..30 {
            agent.set("parts", &i.to_string());
        }
        assert!(
            seen.until(|s| s.at("/shop/VMC_3/parts") == Some(&Value::Int(29)))
                .await
        );
        drop(agent);
        assert!(seen.until(|s| s.state() == Some("down")).await);
        let mut changed = machine();
        changed
            .data_items
            .push(DataItem::new("speed", Category::Sample, "ROTARY_VELOCITY"));
        let agent = Agent::bind(&addr.to_string(), 2, vec![changed])
            .await
            .unwrap();
        agent.set("speed", "1200");
        assert!(
            seen.until(|s| s.at("/shop/VMC_3/speed") == Some(&Value::Float(1200.0)))
                .await,
            "stream {stream}: {:?}",
            seen.values
        );
        bridge.stop().await.unwrap();
    }
}

#[tokio::test]
async fn an_interval_past_the_heartbeat_keeps_the_stream() {
    let agent = Agent::bind("127.0.0.1:0", 1, vec![machine()])
        .await
        .unwrap();
    // 12 s, past the 10 s heartbeat and the 500 ms timeout.
    let (mut bridge, mut seen) = every(&agent, true, 12_000).await;
    // The stream opens after the first read.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asked = agent.requests();
    agent.set("Xabs", "8.5");
    tokio::time::sleep(Duration::from_secs(13)).await;
    assert!(
        seen.until(|s| s.at("/shop/VMC_3/Xact") == Some(&Value::Float(8.5)))
            .await
    );
    assert_eq!(seen.state(), Some("up"), "{:?}", seen.errors);
    assert_eq!(agent.requests(), asked, "the stream was opened again");
    bridge.stop().await.unwrap();
}
