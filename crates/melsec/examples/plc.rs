//! A MELSEC PLC in memory, served over TCP and UDP until stopped: a
//! counter in D0 that goes up each second, a sine wave in D10 and D11 as
//! a 32-bit float, the running flag M0 and a model name.
//!
//! ```text
//! cargo run -p melsec --features server --example plc -- 127.0.0.1:5000 [q|iqr|iqf]
//! ```

use std::time::Duration;

use melsec::server::Server;
use melsec::{Device, Series};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:5000".into());
    let series = args
        .next()
        .map(|s| Series::parse(&s).expect("series"))
        .unwrap_or_default();
    let plc = Server::bind(&addr, series).await.expect("bind");
    println!("MELSEC PLC ({series:?}) on {}", plc.local_addr());
    plc.set_bits(Device::M, 0, &[true]);
    let mut tick = 0u16;
    loop {
        tick = tick.wrapping_add(1);
        plc.set_words(Device::D, 0, &[tick]);
        let wave = (f32::from(tick) / 10.0).sin() * 50.0 + 50.0;
        let bits = wave.to_bits();
        plc.set_words(Device::D, 10, &[bits as u16, (bits >> 16) as u16]);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
