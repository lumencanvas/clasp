//! A simulated J1939 bus behind an slcan adapter on a TCP serial server,
//! for trying the J1939 gateway without a vehicle: an engine (address 0)
//! sends its speed and torque every 100 ms, its coolant temperature and
//! its trouble codes every second (two codes, in a broadcast transfer),
//! and a transmission (address 3) its own, none. They answer requests for
//! engine hours, the VIN and address claims, and the engine runs at the
//! speed a TSC1 asks of it.
//!
//! ```text
//! cargo run -p clasp-industrial --example j1939_sim --features can -- --dbc > truck.dbc
//! cargo run -p clasp-industrial --example j1939_sim --features can [ADDR]
//! clasp bridge -b j1939 -a tcp://127.0.0.1:4002 -o dbc=@truck.dbc
//! ```

use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const DBC: &str = r#"VERSION ""

NS_ :

BS_:

BU_: Engine Transmission Gateway

BO_ 2364540158 EEC1: 8 Engine
 SG_ ActualTorque : 16|8@1+ (1,-125) [-125|125] "%" Gateway
 SG_ EngineSpeed : 24|16@1+ (0.125,0) [0|8031.875] "rpm" Gateway

BO_ 2566844158 ET1: 8 Engine
 SG_ CoolantTemp : 0|8@1+ (1,-40) [-40|210] "degC" Gateway
 SG_ FuelTemp : 8|8@1+ (1,-40) [-40|210] "degC" Gateway

BO_ 2566841854 HOURS: 8 Engine
 SG_ EngineTotalHours : 0|32@1+ (0.05,0) [0|210554060.75] "h" Gateway

BO_ 2348810494 TSC1: 8 Gateway
 SG_ OverrideControlMode : 0|2@1+ (1,0) [0|3] "" Engine
 SG_ RequestedSpeed : 8|16@1+ (0.125,0) [0|8031.875] "rpm" Engine

CM_ SG_ 2364540158 EngineSpeed "SPN 190";
CM_ SG_ 2566844158 CoolantTemp "SPN 110";
CM_ SG_ 2566841854 EngineTotalHours "SPN 247";
BA_DEF_ BO_ "GenMsgCycleTime" INT 0 10000;
BA_DEF_DEF_ "GenMsgCycleTime" 0;
BA_ "GenMsgCycleTime" BO_ 2364540158 100;
BA_ "GenMsgCycleTime" BO_ 2566844158 1000;
"#;

/// An extended frame as an slcan line.
fn frame(id: u32, data: &[u8]) -> String {
    let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
    format!("T{id:08X}{}{hex}\r", data.len())
}

/// A message to every node, in one frame or a broadcast transfer.
fn send(out: &mut String, priority: u32, pgn: u32, sa: u8, data: &[u8]) {
    if data.len() <= 8 {
        out.push_str(&frame((priority << 26) | (pgn << 8) | u32::from(sa), data));
        return;
    }
    let packets = data.len().div_ceil(7);
    let size = (data.len() as u16).to_le_bytes();
    let sa = u32::from(sa);
    out.push_str(&frame(
        0x1CEC_FF00 | sa,
        &[
            32,
            size[0],
            size[1],
            packets as u8,
            0xFF,
            pgn as u8,
            (pgn >> 8) as u8,
            0,
        ],
    ));
    for (i, chunk) in data.chunks(7).enumerate() {
        let mut packet = vec![(i + 1) as u8];
        packet.extend_from_slice(chunk);
        packet.resize(8, 0xFF);
        out.push_str(&frame(0x1CEB_FF00 | sa, &packet));
    }
}

#[derive(Default)]
struct Engine {
    target_rpm: Option<f64>,
}

fn answer(text: &str, engine: &Mutex<Engine>, t: u32) -> String {
    let mut out = String::new();
    let (Some(id), Some(data)) = (text.get(1..9), text.get(10..)) else {
        return out;
    };
    let Ok(id) = u32::from_str_radix(id, 16) else {
        return out;
    };
    let bytes: Vec<u8> = (0..data.len() / 2)
        .filter_map(|i| u8::from_str_radix(&data[i * 2..i * 2 + 2], 16).ok())
        .collect();
    let pf = (id >> 16) & 0xFF;
    let da = (id >> 8) & 0xFF;
    if pf == 0xEA && bytes.len() >= 3 {
        let asked = u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16);
        println!("request for PGN {asked} to {da}");
        match asked {
            0xFEE5 => {
                let hours = (12_345.6 / 0.05) as u32 + t;
                let mut d = hours.to_le_bytes().to_vec();
                d.extend([0xFF; 4]);
                send(&mut out, 6, 0xFEE5, 0, &d);
            }
            0xFEEC => send(&mut out, 6, 0xFEEC, 0, b"1FUJGLDR12LM12345*"),
            0xEE00 => {
                // Engine: function 0; transmission: function 3.
                let engine: u64 = 12345 | (145 << 21) | (1 << 63);
                let gearbox: u64 = 777 | (145 << 21) | (3 << 40) | (1 << 63);
                out.push_str(&frame(0x18EE_FF00, &engine.to_le_bytes()));
                out.push_str(&frame(0x18EE_FF03, &gearbox.to_le_bytes()));
            }
            _ => {}
        }
    } else if pf == 0x00 && da == 0x00 && bytes.len() >= 3 {
        let raw = u16::from_le_bytes([bytes[1], bytes[2]]);
        if raw < 0xFB00 {
            let rpm = f64::from(raw) * 0.125;
            println!("TSC1: run at {rpm} rpm");
            engine.lock().unwrap().target_rpm = Some(rpm);
        }
    }
    out
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--dbc") {
        print!("{DBC}");
        return Ok(());
    }
    let addr = arg.unwrap_or_else(|| "127.0.0.1:4002".into());
    let listener = TcpListener::bind(&addr).await?;
    println!("slcan adapter on tcp://{}", listener.local_addr()?);
    loop {
        let (stream, peer) = listener.accept().await?;
        println!("{peer} connected");
        let engine = Arc::new(Mutex::new(Engine::default()));
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read);
            let mut line = Vec::new();
            let mut open = false;
            let mut tick = tokio::time::interval(Duration::from_millis(100));
            let mut t = 0u32;
            let mut rpm = 800.0f64;
            loop {
                tokio::select! {
                    n = lines.read_until(b'\r', &mut line) => {
                        if n.unwrap_or(0) == 0 {
                            println!("{peer} left");
                            return;
                        }
                        let text = String::from_utf8_lossy(&line).trim().to_string();
                        line.clear();
                        let reply = match text.chars().next() {
                            None => continue,
                            Some('O' | 'L') => { open = true; "\r".to_string() }
                            Some('C') => { open = false; "\r".to_string() }
                            Some('t' | 'T') if !open => "\x07".to_string(),
                            Some('t' | 'T') => {
                                println!("frame {text}");
                                format!("Z\r{}", answer(&text, &engine, t))
                            }
                            Some(_) => "\r".to_string(),
                        };
                        if write.write_all(reply.as_bytes()).await.is_err() { return; }
                    }
                    _ = tick.tick(), if open => {
                        t += 1;
                        let target = engine.lock().unwrap().target_rpm.unwrap_or(800.0 + f64::from(t % 50) * 20.0);
                        rpm += (target - rpm) * 0.3;
                        let raw = ((rpm / 0.125) as u16).to_le_bytes();
                        let torque = (125 + 20 + (t % 10)) as u8;
                        let mut out = String::new();
                        send(&mut out, 3, 0xF004, 0, &[0xFF, 0xFF, torque, raw[0], raw[1], 0xFF, 0xFF, 0xFF]);
                        if t % 10 == 0 {
                            let coolant = (40 + 85 + (t / 100) % 5) as u8;
                            // The fuel temperature sensor is not fitted.
                            send(&mut out, 6, 0xFEEE, 0, &[coolant, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
                            // Amber lamp; coolant temperature high (SPN 110
                            // FMI 0) and oil pressure low (SPN 100 FMI 1).
                            send(&mut out, 6, 0xFECA, 0, &[0x04, 0xFF, 110, 0, 0, 1, 100, 0, 1, 2]);
                            send(&mut out, 6, 0xFECA, 3, &[0x00, 0xFF, 0, 0, 0, 0, 0xFF, 0xFF]);
                        }
                        if write.write_all(out.as_bytes()).await.is_err() { return; }
                    }
                }
            }
        });
    }
}
