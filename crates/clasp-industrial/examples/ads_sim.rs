//! A TwinCAT PLC to try the ADS gateway on: AMS NetId 5.80.201.7.1.1, its
//! runtime on AMS port 851, at 127.0.0.1:48898 unless an address is
//! given. It answers any NetId, as if every computer had a route.
//!
//! ```text
//! cargo run -p clasp-industrial --example ads_sim --features ads [ADDR]
//! clasp bridge -b ads --addr 127.0.0.1 -o 'points=[{"name":"temp","source":"MAIN.fTemp"}]'
//! clasp bridge -b ads --addr 127.0.0.1 --browse MAIN
//! ```
//!
//! On another address, give the gateway `-o target_net_id=5.80.201.7.1.1`:
//! the simulator does not answer the UDP question that asks a PLC for it.
//!
//! Symbols: MAIN.fTemp (REAL, moves), MAIN.bRun (BOOL), MAIN.nCount (DINT,
//! counts), MAIN.sName (STRING(20)), MAIN.aSpeeds (ARRAY [0..3] OF INT),
//! MAIN.stMotor (ST_Motor: fAmps REAL, bOn BOOL), GVL.nSetpoint (INT, at
//! 0x4040:60), GVL.wsLabel (WSTRING(10)).

#[path = "../tests/ads_support/device.rs"]
mod device;

use std::time::Duration;

const NET_ID: [u8; 6] = [5, 80, 201, 7, 1, 1];

#[tokio::main]
async fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:48898".into());
    let plc = device::Plc::start(&addr, NET_ID, None).await;
    println!(
        "ads_sim: TwinCAT PLC 5.80.201.7.1.1 port 851 at {}",
        plc.addr
    );
    let mut t = 0f32;
    let mut count = 7i32;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        t += 1.0;
        count = count.wrapping_add(1);
        let temp = 21.5 + (t / 10.0).sin() * 1.5;
        plc.set("MAIN.fTemp", &((temp * 10.0).round() / 10.0).to_le_bytes());
        plc.set("MAIN.nCount", &count.to_le_bytes());
    }
    plc.stop();
}
