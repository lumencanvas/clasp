//! A Logix controller to try the gateway on, without hardware: a
//! CompactLogix (slot 0) over EtherNet/IP.
//!
//! ```sh
//! cargo run -p clasp-industrial --features logix --example logix_sim -- 127.0.0.1:44818
//! ```
//!
//! What it holds:
//!
//! - `Oven_Temp` a REAL swinging between 18 and 26;
//! - `Line_Pressure` a REAL in bar;
//! - `Run_Cmd` a BOOL, on at start, and `Running`, which follows it;
//! - `Door` a BOOL, open every other 15 s;
//! - `Setpoint` a DINT written by clients (500 at start), and `Speed`, a
//!   DINT easing toward it while running;
//! - `Status` a DINT whose bit 0 is running and bit 1 the door, so
//!   `Status.0` reads one bit;
//! - `Line_Name` a STRING;
//! - `Count` a DINT, one more each second;
//! - `Pump`, a `Motor` UDT: `Amps` (REAL), `Running` (BOOL), `Fault`
//!   (BOOL), `Name` (a string of 20), `History` (INT[5], the last five
//!   speeds);
//! - `Recipe` a DINT[10], and `Program:MainProgram.Step` an INT counting
//!   0 to 9;
//! - `Limit`, a REAL whose External Access is read only.

use enip::server::{Controller, Server, Udt};
use enip::{Type, Value};
use std::time::Duration;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:44818".into());
    let plc = Controller::new();
    plc.set_product_name("1769-L33ER/A LOGIX5333ER");
    let tags = [
        ("Oven_Temp", Value::Real(22.0)),
        ("Line_Pressure", Value::Real(4.2)),
        ("Run_Cmd", Value::Bool(true)),
        ("Running", Value::Bool(false)),
        ("Door", Value::Bool(false)),
        ("Setpoint", Value::Dint(500)),
        ("Speed", Value::Dint(0)),
        ("Status", Value::Dint(0)),
        ("Count", Value::Dint(0)),
        ("Limit", Value::Real(95.0)),
        ("Program:MainProgram.Step", Value::Int(0)),
    ];
    for (name, value) in tags {
        plc.add(name, value).expect("a tag of its own");
    }
    plc.read_only("Limit").expect("Limit was just added");
    plc.add_string("Line_Name", "Line 1").expect("a string tag");
    plc.add_array("Recipe", Type::Dint, &[10])
        .expect("an array tag");
    let motor = Udt::new("Motor")
        .member("Amps", Type::Real)
        .member("Running", Type::Bool)
        .member("Fault", Type::Bool)
        .string("Name", 20)
        .array("History", Type::Int, 5);
    plc.add_udt("Pump", &motor).expect("a UDT tag");
    plc.set_string("Pump.Name", "Feed pump")
        .expect("a string member");

    let server = Server::bind(&addr, plc.clone()).await?;
    println!("Logix controller on {} (slot 0)", server.local_addr()?);
    tokio::spawn(server.run());

    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut n: u64 = 0;
    loop {
        tick.tick().await;
        n += 1;
        let t = n as f64 / 4.0;
        let real = |v: f64| Value::Real(v as f32);
        let _ = plc.set("Oven_Temp", real(22.0 + 4.0 * (t / 10.0).sin()));
        let _ = plc.set("Line_Pressure", real(4.2 + 0.5 * (t / 3.0).sin()));
        let run = plc.get("Run_Cmd") == Some(Value::Bool(true));
        let door = (n / 60) % 2 == 1;
        let _ = plc.set("Running", Value::Bool(run));
        let _ = plc.set("Door", Value::Bool(door));
        let _ = plc.set("Status", Value::Dint(i32::from(run) | i32::from(door) << 1));
        let _ = plc.set("Pump.Running", Value::Bool(run));
        let dint = |name: &str| match plc.get(name) {
            Some(Value::Dint(v)) => v,
            _ => 0,
        };
        let target = if run { dint("Setpoint") } else { 0 };
        let speed = dint("Speed");
        let next = speed + (target - speed).signum() * (target - speed).abs().min(25);
        let _ = plc.set("Speed", Value::Dint(next));
        let _ = plc.set("Pump.Amps", real(f64::from(next) / 100.0));
        if n % 4 == 0 {
            let second = (n / 4) as i32;
            let _ = plc.set("Count", Value::Dint(second));
            let _ = plc.set("Program:MainProgram.Step", Value::Int((second % 10) as i16));
            for i in (1..5).rev() {
                if let Some(before) = plc.get(&format!("Pump.History[{}]", i - 1)) {
                    let _ = plc.set(&format!("Pump.History[{i}]"), before);
                }
            }
            let _ = plc.set("Pump.History[0]", Value::Int(next as i16));
        }
    }
}
