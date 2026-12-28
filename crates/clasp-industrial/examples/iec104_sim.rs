//! A simulated IEC 104 outstation for trying the gateway without a
//! substation: a feeder breaker, its current and voltage, a transformer
//! tap position, an energy counter, and the commands that operate them.
//!
//! ```text
//! cargo run -p clasp-industrial --example iec104_sim --features iec104 [ADDR]
//! ```
//!
//! It listens on 127.0.0.1:2404 unless given another address, with common
//! address 1:
//!
//! | IOA  | What                                   |
//! |------|----------------------------------------|
//! | 100  | breaker position (single point)        |
//! | 101  | earthing switch (double point)         |
//! | 200  | feeder current, A (short float)        |
//! | 201  | busbar voltage, kV (short float)       |
//! | 300  | transformer tap (step position)        |
//! | 400  | energy, kWh (integrated totals)        |
//! | 5000 | breaker command (single, select first) |
//! | 5001 | tap command (step, direct)             |
//! | 6000 | current limit set point (float)        |

use iec60870::prelude::*;
use iec60870::station::CommandMode;
use iec60870::types::{
    BinaryCounterReading, DoublePoint, DoublePointValue, StepDirection, StepPosition,
};
use iec60870::Server;
use std::sync::atomic::{AtomicBool, AtomicI8, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:2404".into());
    let ca = CommonAddress(1);
    let mut db = Database::new();
    db.insert(ca, Ioa(100), true);
    db.insert(ca, Ioa(101), DoublePoint::new(DoublePointValue::Off));
    db.insert(ca, Ioa(200), 112.0f32);
    db.insert(ca, Ioa(201), 11.02f32);
    db.insert(ca, Ioa(300), StepPosition::new(5));
    db.insert(ca, Ioa(400), BinaryCounterReading::new(0));
    db.command(ca, Ioa(5000), CommandKind::Single);
    db.command(ca, Ioa(5001), CommandKind::Step)
        .mode(CommandMode::Direct);
    db.command(ca, Ioa(6000), CommandKind::Float)
        .mode(CommandMode::Direct);

    let server = Server::bind(addr.as_str(), db)?;
    let station = server.handle();
    let closed = Arc::new(AtomicBool::new(true));
    let tap = Arc::new(AtomicI8::new(5));
    let (closed_by, tap_by) = (Arc::clone(&closed), Arc::clone(&tap));
    let handle = server.spawn(move |cmd: &CommandRequest| {
        println!("command {} {:?}", cmd.ioa, cmd.command);
        match cmd.command {
            Command::Single(c) => {
                closed_by.store(c.state(), Ordering::Relaxed);
                let _ = station.update(ca, Ioa(100), c.state());
                Decision::Accept
            }
            Command::Step(c) => {
                let step = if c.direction() == Some(StepDirection::Higher) {
                    1
                } else {
                    -1
                };
                let now = (tap_by.load(Ordering::Relaxed) + step).clamp(1, 17);
                tap_by.store(now, Ordering::Relaxed);
                let _ = station.update(ca, Ioa(300), StepPosition::new(now));
                Decision::Accept
            }
            Command::Float(c) if (0.0..=400.0).contains(&c.value) => Decision::Accept,
            _ => Decision::Refuse,
        }
    })?;
    println!("outstation on {} (common address 1)", handle.local_addr());
    let mut energy = 0i32;
    for t in 0u32.. {
        std::thread::sleep(Duration::from_secs(2));
        let on = closed.load(Ordering::Relaxed);
        let current = if on {
            110.0 + (t % 7) as f32 * 1.5
        } else {
            0.0
        };
        handle.update(ca, Ioa(200), current)?;
        handle.update(ca, Ioa(201), 11.0 + (t % 3) as f32 * 0.02)?;
        energy += (current / 10.0) as i32;
        handle.update(ca, Ioa(400), BinaryCounterReading::new(energy))?;
    }
    Ok(())
}
