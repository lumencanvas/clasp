//! A simulated CANopen bus behind an slcan adapter on a TCP serial server,
//! for trying the gateway without nodes: node 5 an I/O module that sends
//! its inputs in a PDO and a heartbeat, loops its outputs back to its
//! inputs and sends an emergency when its analog output goes over 1000;
//! node 6 a drive that waits for a start and sends its PDO on SYNC.
//!
//! ```text
//! cargo run -p clasp-industrial --example canopen_sim --features can -- --eds > io.eds
//! cargo run -p clasp-industrial --example canopen_sim --features can [ADDR] [--echo]
//! clasp bridge -b canopen -a tcp://127.0.0.1:4004 -o start=true -o sync_ms=100 \
//!   -o 'points=[{"name":"inputs","source":"5 6000.1"},{"name":"position","source":"6 6064","type":"int32"}]'
//! ```

#[path = "../tests/canopen_support/mod.rs"]
mod sim;

use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    let mut addr = "127.0.0.1:4004".to_string();
    let mut echo = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--eds" => {
                print!("{}", sim::EDS_IO);
                return;
            }
            "--echo" => echo = true,
            _ => addr = arg,
        }
    }
    let listener = TcpListener::bind(&addr).await.expect("bind");
    println!(
        "CANopen bus on tcp://{addr} (slcan){}",
        if echo { ", echoing" } else { "" }
    );
    println!("  node 5  SIM-IO 8   I/O module, operational, heartbeat 200 ms");
    println!("  node 6  SIM-DRIVE  drive, pre-operational until started, PDO on SYNC");
    let mut bus = sim::Bus::standard();
    bus.echo = echo;
    sim::serve(listener, Arc::new(Mutex::new(bus))).await;
}
