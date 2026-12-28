//! The MTConnect gateway streaming from an agent in this process: each
//! change on one request, an agent that does not stream asked instead, an
//! overrun read from the current state, and a restart streamed again.

#![cfg(feature = "mtconnect")]

mod mtconnect_support;

use clasp_bridge::{Bridge, BridgeSpec};
use clasp_core::Value;
use mtconnect::server::Agent;
use mtconnect_support::{machine, Seen};
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;

async fn gateway(agent: &Agent, stream: bool) -> (Box<dyn Bridge>, Seen) {
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "shop".into(),
        protocol: "mtconnect".into(),
        addr: agent.local_addr().to_string(),
        options: Some(json!({
            "namespace": "/shop",
            "interval_ms": 100,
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
