//! A simulated wired M-Bus behind a TCP gateway, for trying the gateway
//! without meters: a heat meter at primary address 1 (12345678), a water
//! meter at 2 (87654321) that sends two telegrams, a gas meter at 3
//! (11223344) that reports a temporary error, and a heat meter counting
//! in GJ with no primary address, reached as 55667788. Every request is
//! printed.
//!
//! ```text
//! cargo run -p clasp-industrial --example mbus_sim --features mbus [ADDR] [--echo]
//! clasp bridge -b mbus -a tcp://127.0.0.1:4003 -o slack_ms=20 \
//!   -o 'points=[{"name":"energy","source":"1 energy"},{"name":"water","source":"87654321 volume"}]'
//! ```

#[path = "../tests/mbus_support/mod.rs"]
mod sim;

use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    let mut addr = "127.0.0.1:4003".to_string();
    let mut echo = false;
    for arg in std::env::args().skip(1) {
        if arg == "--echo" {
            echo = true;
        } else {
            addr = arg;
        }
    }
    let listener = TcpListener::bind(&addr).await.expect("bind");
    println!(
        "M-Bus on tcp://{addr}{}",
        if echo { ", echoing" } else { "" }
    );
    for m in &sim::Line::standard().meters {
        println!("  primary {:3}  {:08}  {:?}", m.primary, m.id, m.model);
    }
    let mut line = sim::Line::standard();
    line.echo = echo;
    let line = Arc::new(Mutex::new(line));
    let shown = Arc::clone(&line);
    tokio::spawn(async move {
        let mut seen = 0;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let line = shown.lock().unwrap();
            for frame in &line.heard[seen..] {
                println!("< {frame}");
            }
            seen = line.heard.len();
        }
    });
    sim::serve(listener, line).await.ok();
}
