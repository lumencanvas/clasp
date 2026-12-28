//! A station's GOOSE, recorded to a capture file: the publishers of the
//! control blocks in examples/goose_station.scd, sending the states a test
//! scripts, with every retransmission the kit's scheduler makes between.

#![allow(dead_code)]

use iec61850_kit::common::{Instant, TimeQuality, UtcTime};
use iec61850_kit::pcap::Writer;
use iec61850_kit::proto::data::Value as Mms;
use iec61850_kit::proto::goose::Publisher;
use iec61850_kit::scl::Scl;
use iec61850_kit::MacAddr;
use std::path::{Path, PathBuf};

pub const STATION: &str = include_str!("../../examples/goose_station.scd");
pub const TRIP: &str = "BAY1LD0/LLN0$GO$gcbTrip";
pub const MEAS: &str = "BAY2LD0/LLN0$GO$gcbMeas";

/// What a publisher does at a moment of the recording.
pub enum Act {
    /// Send a new state.
    State(Vec<Mms>),
    /// Fall silent.
    Stop,
    /// Mark its frames as a test set's from now on.
    Simulation(bool),
}

pub struct Event {
    pub at_ms: u64,
    pub gocb: &'static str,
    pub act: Act,
}

pub fn good() -> Mms {
    Mms::BitString {
        unused: 3,
        bytes: vec![0, 0],
    }
}

pub fn questionable() -> Mms {
    Mms::BitString {
        unused: 3,
        bytes: vec![0b1100_0000, 0],
    }
}

/// A double point: 2 on, 1 off.
pub fn dbpos(on: bool) -> Mms {
    Mms::BitString {
        unused: 6,
        bytes: vec![if on { 0x80 } else { 0x40 }],
    }
}

pub fn time(ms: u64) -> UtcTime {
    UtcTime::from_unix_nanos(
        1_798_000_000_000_000_000 + ms * 1_000_000,
        TimeQuality::SYNCHRONIZED,
    )
}

/// The trip's data set: `PTRC1.Tr` whole, then `XCBR1.Pos` value and quality.
pub fn trip(tripped: bool, closed: bool, ms: u64) -> Vec<Mms> {
    vec![
        Mms::Structure(vec![Mms::Boolean(tripped), good(), Mms::UtcTime(time(ms))]),
        dbpos(closed),
        good(),
    ]
}

/// The measurement's data set: `MMXU1.Hz.mag` (a structure of `f`), its quality.
pub fn meas(hz: f32, quality: Mms) -> Vec<Mms> {
    vec![Mms::Structure(vec![Mms::Float32(hz)]), quality]
}

/// A scratch path for a capture, removed when the test's `Scratch` drops.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("clasp-goose-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir.join("station.pcap"))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(dir) = self.0.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Record `until_ms` of the station to `path`: each publisher starts with
/// its first state at 0 and acts as `events` say.
pub fn record(path: &Path, events: &[Event], until_ms: u64) {
    let src = MacAddr::parse("02-00-00-00-00-01").unwrap();
    let scl = Scl::parse(STATION).unwrap();
    let mut publishers: Vec<(&str, Publisher, bool)> = Vec::new();
    for (ied, gocb, first) in [
        ("BAY1", TRIP, trip(false, true, 0)),
        ("BAY2", MEAS, meas(50.0, good())),
    ] {
        let model = scl.model(Some(ied)).unwrap();
        let config = model.goose_publisher_config(gocb, src).unwrap();
        let publisher = Publisher::new(config, &first, time(0)).unwrap();
        publishers.push((gocb, publisher, true));
    }
    let mut out = Writer::create(path).unwrap();
    let ns = |ms: u64| ms * 1_000_000;
    let mut done = vec![false; events.len()];
    let mut now = 0u64;
    while now <= ns(until_ms) {
        for (i, e) in events.iter().enumerate() {
            if done[i] || ns(e.at_ms) > now {
                continue;
            }
            done[i] = true;
            let Some((_, p, on)) = publishers.iter_mut().find(|(g, _, _)| *g == e.gocb) else {
                continue;
            };
            match &e.act {
                Act::State(values) => p.publish(Instant(now), values, time(e.at_ms)).unwrap(),
                Act::Stop => *on = false,
                Act::Simulation(sim) => p.set_simulation(*sim),
            }
        }
        for (_, p, on) in &mut publishers {
            p.on_timeout(Instant(now)).unwrap();
            if let Some(frame) = p.poll_transmit() {
                if *on {
                    out.write(now, frame).unwrap();
                }
            }
        }
        // The next moment anything happens.
        let next_event = events
            .iter()
            .zip(&done)
            .filter(|(_, d)| !**d)
            .map(|(e, _)| ns(e.at_ms))
            .min();
        let next_send = publishers
            .iter()
            .filter_map(|(_, p, _)| p.next_timeout())
            .map(|t| t.0)
            .filter(|t| *t > now)
            .min();
        match next_event.into_iter().chain(next_send).min() {
            Some(next) if next > now => now = next,
            _ => now += 1_000_000,
        }
    }
    out.finish().unwrap();
}
