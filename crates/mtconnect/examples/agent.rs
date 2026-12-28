//! An MTConnect agent in memory for one milling machine, served until
//! stopped: availability, execution, the X axis position, the spindle
//! speed, a part count and a condition that faults now and then.
//!
//! ```text
//! cargo run -p mtconnect --features server --example agent -- 127.0.0.1:5000
//! ```

use std::time::Duration;

use mtconnect::server::Agent;
use mtconnect::{Category, DataItem, Device, Level};

#[tokio::main]
async fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:5000".into());
    let device = Device::new(
        "vmc",
        "VMC-3Axis",
        vec![
            DataItem::new("avail", Category::Event, "AVAILABILITY"),
            DataItem::new("exec", Category::Event, "EXECUTION").at(&["controller", "path"]),
            DataItem::new("parts", Category::Event, "PART_COUNT").at(&["controller", "path"]),
            DataItem::new("Xabs", Category::Sample, "POSITION")
                .named("Xact")
                .sub_type("ACTUAL")
                .units("MILLIMETER")
                .at(&["base", "X"]),
            DataItem::new("Srpm", Category::Sample, "ROTARY_VELOCITY")
                .sub_type("ACTUAL")
                .units("REVOLUTION/MINUTE")
                .at(&["base", "C"]),
            DataItem::new("spindle_cond", Category::Condition, "SYSTEM").at(&["base", "C"]),
        ],
    );
    let agent = Agent::bind(&addr, 1, vec![device]).await.expect("bind");
    println!("MTConnect agent on {}", agent.url());
    agent.set("avail", "AVAILABLE");
    agent.set("exec", "ACTIVE");
    agent.set_condition("spindle_cond", Level::Normal, "");
    let mut tick = 0u64;
    loop {
        tick += 1;
        let x = (tick as f64 / 5.0).sin() * 200.0;
        agent.set("Xabs", &format!("{x:.3}"));
        agent.set("Srpm", if tick % 20 < 15 { "12000" } else { "0" });
        if tick % 10 == 0 {
            agent.set("parts", &(tick / 10).to_string());
        }
        match tick % 30 {
            25 => agent.set_condition("spindle_cond", Level::Fault, "Spindle overload"),
            0 => agent.set_condition("spindle_cond", Level::Normal, ""),
            _ => {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
