//! The same load against CLASP, an MQTT broker or Centrifugo, measured by
//! the same code (see `clasp_bench::compare`).
//!
//! ```text
//! clasp-compare --proto mqtt --url mqtt://10.0.0.2:1883 --kind rooms \
//!     --connections 5000 --room 50 --rate 0.2 --out rooms-mqtt.json
//! ```

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;

use clasp_bench::compare::wire::Proto;
use clasp_bench::compare::{self, Kind, Options};

#[derive(Parser)]
#[command(name = "clasp-compare", version, about = "One load, several servers")]
struct Cli {
    #[arg(long, value_enum)]
    proto: Proto,
    /// ws://host:7330 (CLASP), mqtt://host:1883, or
    /// ws://host:8000/connection/websocket (Centrifugo).
    #[arg(long)]
    url: String,
    #[arg(long, value_enum)]
    kind: Kind,
    #[arg(long, default_value_t = 1000)]
    connections: usize,
    /// Connections per room (rooms).
    #[arg(long, default_value_t = 50)]
    room: usize,
    /// Messages a second from each publisher.
    #[arg(long, default_value_t = 1.0)]
    rate: f64,
    #[arg(long, default_value_t = 5.0)]
    warmup_secs: f64,
    #[arg(long, default_value_t = 30.0)]
    secs: f64,
    #[arg(long, default_value_t = 1000.0)]
    connect_rate: f64,
    #[arg(long, default_value_t = 10.0)]
    connect_timeout_secs: f64,
    #[arg(long)]
    out: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let c = Cli::parse();
    let report = compare::run(Options {
        proto: c.proto,
        url: c.url,
        kind: c.kind,
        connections: c.connections,
        room: c.room,
        rate: c.rate,
        warmup_secs: c.warmup_secs,
        secs: c.secs,
        connect_rate: c.connect_rate,
        connect_timeout_secs: c.connect_timeout_secs,
    })
    .await?;
    let json = serde_json::to_string_pretty(&report)?;
    if let Some(path) = c.out {
        std::fs::write(path, &json)?;
    }
    let l = &report.latency_us;
    eprintln!(
        "{:?} {:?}: {} of {} connected, {} open at end; sent {}, delivered {} of {} ({:.2}%), {:.0}/s; latency p50 {} p99 {} max {} us; client CPU {:.2}/s",
        report.options.proto,
        report.options.kind,
        report.connected,
        report.options.connections,
        report.open_at_end,
        report.sent,
        report.delivered,
        report.expected,
        report.delivery_ratio * 100.0,
        report.delivered_per_sec,
        l.p50,
        l.p99,
        l.max,
        report.client.cpu_per_sec
    );
    Ok(())
}
