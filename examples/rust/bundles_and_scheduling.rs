//! CLASP Bundles & Scheduling Example (Rust)
//!
//! Demonstrates atomic bundles and scheduled execution.
//!
//! Usage:
//!   cargo run -p clasp-examples --example bundles_and_scheduling

use clasp_client::Clasp;
use clasp_core::{Message, PublishMessage, SetMessage, SignalType, Value};
use serde_json::json;
use std::env;
use std::time::{Duration, Instant};

/// A SET for a bundle.
fn set(address: &str, value: impl Into<Value>) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: value.into(),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

/// An event for a bundle.
fn emit(address: &str, payload: impl Into<Value>) -> Message {
    Message::Publish(PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Event),
        value: None,
        payload: Some(payload.into()),
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    println!("=== CLASP Bundles & Scheduling Example (Rust) ===\n");

    let url = env::var("CLASP_URL").unwrap_or_else(|_| "ws://localhost:7330".to_string());

    let client = Clasp::builder(&url).name("Bundle Demo").connect().await?;
    println!("Connected to CLASP server");

    // Print every change, with the time since the start that it arrived.
    let started = Instant::now();
    client
        .subscribe("/show/**", move |value, address| {
            let at = started.elapsed().as_secs_f64();
            println!("[+{:.3}s] {} = {:?}", at, address, value);
        })
        .await?;

    tokio::time::sleep(Duration::from_millis(100)).await;

    // =====================
    // 1. Atomic Bundle
    // =====================
    println!("\n--- 1. Atomic Bundle ---");
    println!("Setting multiple values atomically...");

    client
        .bundle(vec![
            set("/show/scene/active", "sunset"),
            set("/show/lights/1/brightness", 0.8),
            set(
                "/show/lights/1/color",
                json!({"r": 255, "g": 180, "b": 100}),
            ),
            set("/show/lights/2/brightness", 0.6),
            emit("/show/scene/activated", json!({"name": "sunset"})),
        ])
        .await?;
    println!("Atomic bundle sent!");

    tokio::time::sleep(Duration::from_millis(500)).await;

    // =====================
    // 2. Scheduled Bundle
    // =====================
    println!("\n--- 2. Scheduled Bundle ---");

    let execute_at = client.time() + 2_000_000; // server time, 2 seconds from now
    println!("Scheduling bundle for 2 seconds from now...");

    client
        .bundle_at(
            vec![
                set("/show/scheduled/counter", 1),
                emit("/show/scheduled/triggered", json!({"scheduled": true})),
            ],
            execute_at,
        )
        .await?;

    println!("Scheduled bundle sent! Waiting for execution...");
    tokio::time::sleep(Duration::from_millis(2500)).await;

    // =====================
    // 3. Chained Animation
    // =====================
    println!("\n--- 3. Chained Scheduled Bundles (Animation) ---");
    println!("Creating a 5-step fade animation...");

    let animation_start = client.time() + 500_000;
    let step_duration = 200_000;

    for i in 0..=5u64 {
        client
            .bundle_at(
                vec![
                    set("/show/animation/brightness", i as f64 / 5.0),
                    set("/show/animation/step", i as i64),
                ],
                animation_start + i * step_duration,
            )
            .await?;
    }

    println!("Animation scheduled! Watching...");
    tokio::time::sleep(Duration::from_millis(2000)).await;

    // =====================
    // 4. Mixed Bundle
    // =====================
    println!("\n--- 4. Mixed Bundle with Events and Params ---");

    client
        .bundle(vec![
            set("/show/cue/current", "intro"),
            set("/show/cue/progress", 0),
            emit("/show/cue/started", json!({"name": "intro"})),
        ])
        .await?;
    println!("Mixed bundle sent!");

    tokio::time::sleep(Duration::from_millis(500)).await;

    client.close().await;
    println!("\n=== Bundle demos complete ===");
    Ok(())
}
