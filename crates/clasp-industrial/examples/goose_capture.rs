//! A station's GOOSE to try the gateway on, written to a capture file: the
//! two bays of examples/goose_station.scd for a minute. BAY1's protection
//! trips at 10 s and its breaker opens, the breaker closes again at 30 s;
//! BAY2's frequency moves every two seconds, its quality questionable for
//! a while, and BAY2 goes silent at 45 s. Every retransmission is in it,
//! as a real publisher sends them. Nothing is sent on a network.
//!
//! cargo run -p clasp-industrial --features iec61850-goose --example goose_capture [file.pcap]
//!
//! The file is goose_station.pcap unless given; play it to the gateway as
//! its `capture`.

use iec61850_kit::common::{Instant, TimeQuality, UtcTime};
use iec61850_kit::pcap::Writer;
use iec61850_kit::proto::data::Value;
use iec61850_kit::proto::goose::Publisher;
use iec61850_kit::scl::Scl;
use iec61850_kit::MacAddr;

const STATION: &str = include_str!("goose_station.scd");
const SECONDS: u64 = 60;

fn quality(questionable: bool) -> Value {
    Value::BitString {
        unused: 3,
        bytes: vec![if questionable { 0b1100_0000 } else { 0 }, 0],
    }
}

/// The time `ms` into the recording, which starts when the example runs.
fn at(ms: u64) -> UtcTime {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let start = *START.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
    });
    UtcTime::from_unix_nanos(start + ms * 1_000_000, TimeQuality::SYNCHRONIZED)
}

/// BAY1's data set at `ms`: the trip, as a whole data object, and the
/// breaker's position with its quality.
fn bay1(ms: u64) -> Vec<Value> {
    let tripped = (10_000..10_200).contains(&ms);
    let closed = !(10_050..30_000).contains(&ms);
    let changed = [0, 10_000, 10_050, 10_200, 30_000]
        .into_iter()
        .filter(|t| *t <= ms)
        .max()
        .unwrap_or(0);
    vec![
        Value::Structure(vec![
            Value::Boolean(tripped),
            quality(false),
            Value::UtcTime(at(changed)),
        ]),
        Value::BitString {
            unused: 6,
            bytes: vec![if closed { 0x80 } else { 0x40 }],
        },
        quality(false),
    ]
}

/// BAY2's frequency and its quality at `ms`.
fn bay2(ms: u64) -> Vec<Value> {
    let step = ms / 2000;
    let hz = 50.0 + ((step % 7) as f32 - 3.0) * 0.02;
    vec![
        Value::Structure(vec![Value::Float32(hz)]),
        quality((20_000..26_000).contains(&ms)),
    ]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "goose_station.pcap".into());
    let scl = Scl::parse(STATION)?;
    let src = MacAddr::parse("02-00-00-00-00-01")?;
    let trip = "BAY1LD0/LLN0$GO$gcbTrip";
    let meas = "BAY2LD0/LLN0$GO$gcbMeas";
    let config = |ied: &str, gocb: &str| scl.model(Some(ied))?.goose_publisher_config(gocb, src);
    let mut bays = [
        (
            Publisher::new(config("BAY1", trip)?, &bay1(0), at(0))?,
            bay1 as fn(u64) -> Vec<Value>,
            u64::MAX,
        ),
        (
            Publisher::new(config("BAY2", meas)?, &bay2(0), at(0))?,
            bay2,
            45_000,
        ),
    ];
    let mut out = Writer::create(&path)?;
    let mut frames = 0;
    // A millisecond at a time: each bay's state, then what it sends.
    for ms in 0..=SECONDS * 1000 {
        let now = Instant(ms * 1_000_000);
        for (publisher, state, silent_from) in &mut bays {
            publisher.publish_if_changed(now, &state(ms), at(ms))?;
            publisher.on_timeout(now)?;
            if let Some(frame) = publisher.poll_transmit() {
                if ms < *silent_from {
                    out.write(now.0, frame)?;
                    frames += 1;
                }
            }
        }
    }
    out.finish()?;
    println!("{frames} GOOSE frames, {SECONDS} s of the station, written to {path}");
    Ok(())
}
