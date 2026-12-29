//! An S7 PLC to try the gateway on, without hardware: a CPU at rack 0,
//! slot 1 (as an S7-1200 or S7-1500 is) with PUT/GET permitted.
//!
//! ```sh
//! cargo run -p clasp-industrial --features s7 --example s7_sim -- 127.0.0.1:1102
//! ```
//!
//! What it holds:
//!
//! - `DB1.DBD0` a temperature, a real swinging between 18 and 26;
//! - `DB1.DBW4` a pressure in tenths of a bar, an int;
//! - `DB1.DBX6.0` running, which follows the run command `M0.0`;
//! - `DB1.DBX6.1` door open, every other 15 s;
//! - `DB1.DBW8` a setpoint, an int written by clients (500 at start);
//! - `DB1.DBW12` the pump's speed, an int easing toward the setpoint while
//!   running;
//! - `DB1.DBB14` the line's name, a STRING[20];
//! - `DB1.DBD36` a counter, a dint, one more each second;
//! - `M0.0` the run command, on at start; `Q0.0` a lamp;
//! - `IW64` an analog input, raw 0 to 27648 as S7 modules read;
//! - `DB2` does not exist, and `DB1` ends at byte 63.

use s7comm::server::{Memory, Server};
use s7comm::Area;
use std::time::Duration;

const DB1: Area = Area::DataBlock(1);

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:1102".into());
    let memory = Memory::new();
    memory.add_db(1, 64);
    let name = b"Line 1";
    let mut string = vec![20, name.len() as u8];
    string.extend_from_slice(name);
    memory.write(DB1, 14, &string).unwrap();
    memory.write(DB1, 8, &500i16.to_be_bytes()).unwrap();
    memory.write_bit(Area::Flags, 0, 0, true).unwrap();

    let server = Server::bind(&addr, memory.clone()).await?.rack_slot(0, 1);
    println!("S7 PLC on {} (rack 0, slot 1)", server.local_addr()?);
    tokio::spawn(server.run());

    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut n: u64 = 0;
    loop {
        tick.tick().await;
        n += 1;
        let t = n as f64 / 4.0;
        let temp = 22.0 + 4.0 * (t / 10.0).sin();
        memory.write(DB1, 0, &(temp as f32).to_be_bytes()).unwrap();
        let pressure = 42 + ((t / 3.0).sin() * 5.0) as i16;
        memory.write(DB1, 4, &pressure.to_be_bytes()).unwrap();
        let run = memory.read_bit(Area::Flags, 0, 0).unwrap();
        memory.write_bit(DB1, 6, 0, run).unwrap();
        memory.write_bit(DB1, 6, 1, (n / 60) % 2 == 1).unwrap();
        let setpoint = i16::from_be_bytes(memory.read(DB1, 8, 2).unwrap().try_into().unwrap());
        let speed = i16::from_be_bytes(memory.read(DB1, 12, 2).unwrap().try_into().unwrap());
        let target = if run { setpoint } else { 0 };
        let next = speed + (target - speed).signum() * (target - speed).abs().min(25);
        memory.write(DB1, 12, &next.to_be_bytes()).unwrap();
        if n % 4 == 0 {
            memory
                .write(DB1, 36, &((n / 4) as i32).to_be_bytes())
                .unwrap();
        }
        let analog = (13824.0 + 13824.0 * (t / 7.0).sin()) as i16;
        memory
            .write(Area::Inputs, 64, &analog.to_be_bytes())
            .unwrap();
    }
}
