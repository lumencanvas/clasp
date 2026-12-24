//! CLASP Signal Types Example (Rust)
//!
//! Demonstrates the five signal types. One client sends and another listens:
//! a router does not send a client its own events, streams, gestures or
//! timelines (it does send its own param changes to a matching subscription).
//!
//! - Param: Stateful values
//! - Event: One-shot triggers
//! - Stream: High-frequency data
//! - Gesture: Phased input
//! - Timeline: Automation
//!
//! Usage:
//!   cargo run -p clasp-examples --example signal_types

use clasp_client::{Clasp, SubscribeLimits};
use clasp_core::{EasingType, GesturePhase, TimelineData, TimelineKeyframe};
use serde_json::json;
use std::env;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    println!("=== CLASP Signal Types Example (Rust) ===\n");

    let url = env::var("CLASP_URL").unwrap_or_else(|_| "ws://localhost:7330".to_string());

    let client = Clasp::builder(&url)
        .name("Signal Types Sender")
        .connect()
        .await?;
    let listener = Clasp::builder(&url)
        .name("Signal Types Listener")
        .connect()
        .await?;
    println!("Connected to CLASP server");

    // =====================
    // 1. PARAM
    // =====================
    println!("\n--- 1. PARAM (Stateful Values) ---");

    listener
        .subscribe("/mixer/**", |value, address| {
            println!("[PARAM] {} = {:?}", address, value);
        })
        .await?;

    tokio::time::sleep(Duration::from_millis(100)).await;

    client.set("/mixer/master/volume", 0.8).await?;
    client.set("/mixer/master/mute", false).await?;
    client.set("/mixer/channel/1/volume", 0.65).await?;

    tokio::time::sleep(Duration::from_millis(300)).await;

    // The subscription keeps the listener's cached value current.
    if let Some(vol) = listener.cached("/mixer/master/volume") {
        println!("\nCached master volume: {:?}", vol);
    }

    // =====================
    // 2. EVENT
    // =====================
    println!("\n--- 2. EVENT (One-Shot Triggers) ---");

    listener
        .subscribe("/cue/**", |payload, address| {
            println!("[EVENT] {}: {:?}", address, payload);
        })
        .await?;

    tokio::time::sleep(Duration::from_millis(100)).await;

    client
        .emit("/cue/go", json!({"cue_id": "intro", "fade_time": 2.0}))
        .await?;
    client
        .emit("/cue/stop", json!({"immediate": false}))
        .await?;

    tokio::time::sleep(Duration::from_millis(300)).await;

    // =====================
    // 3. STREAM
    // =====================
    println!("\n--- 3. STREAM (High-Frequency Data) ---");

    let stream_count = Arc::new(AtomicU32::new(0));
    let count_clone = stream_count.clone();

    // At most 30 updates a second for each address.
    listener
        .subscribe_with(
            "/sensor/**",
            SubscribeLimits::max_rate(30),
            move |value, address| {
                let count = count_clone.fetch_add(1, Ordering::Relaxed) + 1;
                if count.is_multiple_of(10) {
                    println!("[STREAM] {} = {:?} (received {})", address, value, count);
                }
            },
        )
        .await?;

    tokio::time::sleep(Duration::from_millis(100)).await;

    println!("Streaming 60 values at 60 Hz...");
    for i in 0..60 {
        let t = i as f64 / 60.0;
        let angle = t * std::f64::consts::PI * 2.0;
        client
            .stream(
                "/sensor/accelerometer",
                json!({"x": angle.sin(), "y": angle.cos(), "z": 0.98}),
            )
            .await?;
        tokio::time::sleep(Duration::from_millis(16)).await;
    }

    tokio::time::sleep(Duration::from_millis(300)).await;
    println!(
        "Sent 60 stream values, received {}",
        stream_count.load(Ordering::Relaxed)
    );

    // =====================
    // 4. GESTURE
    // =====================
    println!("\n--- 4. GESTURE (Phased Input) ---");

    listener
        .subscribe("/input/**", |payload, address| {
            println!("[GESTURE] {} {:?}", address, payload);
        })
        .await?;

    tokio::time::sleep(Duration::from_millis(100)).await;

    let gesture_id = 1;
    client
        .gesture(
            "/input/mouse",
            gesture_id,
            GesturePhase::Start,
            json!({"x": 100, "y": 100}),
        )
        .await?;
    for i in 1..=5 {
        client
            .gesture(
                "/input/mouse",
                gesture_id,
                GesturePhase::Move,
                json!({"x": 100 + i * 20, "y": 100 + i * 10}),
            )
            .await?;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    client
        .gesture(
            "/input/mouse",
            gesture_id,
            GesturePhase::End,
            json!({"x": 200, "y": 150}),
        )
        .await?;

    tokio::time::sleep(Duration::from_millis(300)).await;

    // =====================
    // 5. TIMELINE
    // =====================
    println!("\n--- 5. TIMELINE (Automation) ---");

    listener
        .subscribe("/automation/**", |value, address| {
            // A timeline arrives as a map value; the subscriber plays it.
            match TimelineData::from_value(&value) {
                Some(timeline) => println!(
                    "[TIMELINE] {}: {} keyframes over {} us, loop={}",
                    address,
                    timeline.keyframes.len(),
                    timeline.duration(),
                    timeline.loop_
                ),
                None => println!("[TIMELINE] {}: {:?}", address, value),
            }
        })
        .await?;

    tokio::time::sleep(Duration::from_millis(100)).await;

    // Keyframe times are microseconds from the start.
    let keyframe = |time: u64, value: f64, easing: EasingType| TimelineKeyframe {
        time,
        value: value.into(),
        easing,
        bezier: None,
    };
    client
        .timeline(
            "/automation/light/brightness",
            TimelineData::new(vec![
                keyframe(0, 0.0, EasingType::Linear),
                keyframe(1_000_000, 1.0, EasingType::EaseOut),
                keyframe(3_000_000, 1.0, EasingType::Linear),
                keyframe(5_000_000, 0.0, EasingType::EaseIn),
            ])
            .with_loop(true),
        )
        .await?;

    tokio::time::sleep(Duration::from_millis(300)).await;

    println!("\n=== Signal Type Summary ===");
    println!("| Type     | QoS     | Persists | Use Case                    |");
    println!("|----------|---------|----------|-----------------------------|");
    println!("| Param    | Confirm | Yes      | Faders, settings, state     |");
    println!("| Event    | Confirm | No       | Button press, cue trigger   |");
    println!("| Stream   | Fire    | No       | Sensors, meters (30-60Hz)   |");
    println!("| Gesture  | Fire    | No       | Touch, pen, mouse drag      |");
    println!("| Timeline | Commit  | No       | Animation, automation       |");

    client.close().await;
    listener.close().await;
    println!("\n=== Signal types demo complete ===");
    Ok(())
}
