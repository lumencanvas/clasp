//! Example: Embedding a CLASP Router in Your Application
//!
//! Runs a CLASP router inside this program, next to its own logic. Useful for:
//! - Custom servers that need CLASP functionality
//! - Applications that want to expose state via CLASP
//! - IoT hubs that collect sensor data
//!
//! The application publishes through an ordinary client connected to its own
//! router, so subscribers get its values the same way they get anyone's.
//!
//! # Run
//!
//! ```bash
//! cargo run -p clasp-examples --example embedded-server
//! ```
//!
//! Then subscribe from another client, for example:
//! ```bash
//! clasp sub "/system/**" --url ws://localhost:7330
//! ```

use clasp_client::Clasp;
use clasp_core::SecurityMode;
use clasp_router::{Router, RouterConfig};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LISTEN: &str = "0.0.0.0:7330";
const LOCAL_URL: &str = "ws://127.0.0.1:7330";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    println!("CLASP router embedded in your application");

    let router = Router::new(RouterConfig {
        name: "Embedded Server".to_string(),
        security_mode: SecurityMode::Open,
        max_sessions: 100,
        ..Default::default()
    });
    tokio::spawn(async move {
        if let Err(e) = router.serve_websocket(LISTEN).await {
            eprintln!("router stopped: {e}");
        }
    });

    // The application's own client, once the router is listening.
    let app = loop {
        match Clasp::builder(LOCAL_URL)
            .name("Embedded App")
            .connect()
            .await
        {
            Ok(client) => break client,
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    };

    // Commands from other clients.
    app.subscribe("/commands/**", |value, address| {
        println!("Received command: {} = {:?}", address, value);
    })
    .await?;

    println!("\nServing on ws://localhost:7330");
    println!("Subscribe to:");
    println!("  /system/cpu          - CPU usage (0.0-1.0)");
    println!("  /system/memory       - Memory usage (0.0-1.0)");
    println!("  /sensors/temperature - Temperature (C)");
    println!("  /system/uptime       - Uptime (seconds)");
    println!("Send commands to /commands/**. Ctrl+C to stop.\n");

    // Your business logic: here, simulated sensor readings once a second.
    let mut rng = Lcg::seeded();
    for tick in 0i64.. {
        let cpu = 0.2 + rng.next() * 0.6;
        let memory = 0.4 + rng.next() * 0.3;
        let temperature = 20.0 + rng.next() * 15.0;

        app.set("/system/cpu", cpu).await?;
        app.set("/system/memory", memory).await?;
        app.set("/sensors/temperature", temperature).await?;
        app.set("/system/uptime", tick).await?;

        println!(
            "Published: cpu={:.1}%, mem={:.1}%, temp={:.1} C, uptime={}s",
            cpu * 100.0,
            memory * 100.0,
            temperature,
            tick
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
}

/// A tiny pseudo-random generator, so the example needs no extra crate.
struct Lcg(u64);

impl Lcg {
    fn seeded() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        Self(nanos | 1)
    }

    /// A number in 0.0..1.0.
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}
