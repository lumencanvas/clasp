//! An IEC 61850 IED to try the gateway on: one bay (examples/iec61850_bay.icd)
//! served by the iec61850-kit server, its power and frequency moving, its
//! trip going on and off, and its breaker following the CSWI1 control.
//!
//! cargo run -p clasp-industrial --features iec61850 --example iec61850_sim [addr]
//!
//! The address is 127.0.0.1:10102 unless given (102 needs root).

use iec61850_kit::proto::data::Value;
use iec61850_kit::server::{Ied, Server, Stage};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

const BAY: &str = include_str!("iec61850_bay.icd");

fn main() -> iec61850_kit::Result<()> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:10102".into());
    let mut server = Server::bind(&addr, Ied::from_scl(BAY, Some("BAY1"))?)?;
    let updates = server.handle();
    // The breaker follows its control, from a thread of its own: the
    // server is not to be changed from inside its control hook.
    let breaker = server.handle();
    let (follow, positions) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for position in positions {
            breaker
                .txn()
                .set("BAY1LD0/XCBR1$ST$Pos$stVal", position)
                .commit();
        }
    });
    let follow = Mutex::new(follow);
    server.on_control(Box::new(move |event| {
        if event.stage == Stage::Operate && event.object.ends_with("CSWI1$CO$Pos") {
            println!("breaker: {:?}", event.request.ctl_val);
            let _ = follow.lock().unwrap().send(event.request.ctl_val.clone());
        }
        Ok(())
    }));
    updates
        .txn()
        .set("BAY1LD0/PTOC1$SP$StrVal$setMag$f", Value::Float32(400.0))
        .set("BAY1LD0/PTOC1$SP$OpDlTmms$setVal", Value::Integer(120))
        .commit();
    std::thread::spawn(move || {
        let mut n = 0u32;
        loop {
            let t = f64::from(n) / 10.0;
            let watts = 1200.0 + 300.0 * t.sin();
            let hz = 50.0 + 0.05 * (t / 3.0).sin();
            let mut txn = updates.txn();
            txn.set("BAY1LD0/MMXU1$MX$TotW$mag$f", Value::Float32(watts as f32))
                .set("BAY1LD0/MMXU1$MX$Hz$mag$f", Value::Float32(hz as f32));
            if n % 20 == 0 {
                txn.set("BAY1LD0/PTRC1$ST$Tr$general", Value::Boolean(n % 40 == 0));
            }
            txn.commit();
            n = n.wrapping_add(1);
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    println!("IEC 61850 bay BAY1 on {addr}");
    server.run()
}
