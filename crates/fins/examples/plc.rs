//! An Omron PLC in memory, served over FINS/UDP and FINS/TCP until
//! stopped: a counter in D0 that goes up each second, a sine wave in D10
//! and D11 as a 32-bit float, the running bit W0.00, and a model name.
//!
//! ```text
//! cargo run -p fins --features server --example plc -- 127.0.0.1:9600
//! ```

use std::time::Duration;

use fins::server::Server;
use fins::Area;

#[tokio::main]
async fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:9600".into());
    let plc = Server::bind(&addr).await.expect("bind");
    println!(
        "Omron PLC, FINS node {}, on {}",
        fins::server::NODE,
        plc.local_addr()
    );
    plc.set_bits(Area::Work, 0, 0, &[true]);
    let mut tick = 0u16;
    loop {
        tick = tick.wrapping_add(1);
        plc.set_words(Area::Dm, 0, &[tick]);
        let wave = (f32::from(tick) / 10.0).sin() * 50.0 + 50.0;
        let bits = wave.to_bits();
        // Low word first, as the CPU holds a REAL.
        plc.set_words(Area::Dm, 10, &[bits as u16, (bits >> 16) as u16]);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
