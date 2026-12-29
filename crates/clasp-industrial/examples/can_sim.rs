//! A simulated CAN bus behind an slcan adapter on a TCP serial server, for
//! trying the gateway without a vehicle or bench: an engine sends its
//! speed, temperature and gear every 100 ms, and a dashboard its fuel and
//! odometer, multiplexed, every 500 ms. Frames sent to it are printed, and
//! a gear sent to the engine (EngineCmd) is what it reports next.
//!
//! ```text
//! cargo run -p clasp-industrial --example can_sim --features can -- --dbc > engine.dbc
//! cargo run -p clasp-industrial --example can_sim --features can [ADDR]
//! clasp bridge -b can -a tcp://127.0.0.1:4001 -o dbc=@engine.dbc
//! ```

use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const DBC: &str = r#"VERSION ""

NS_ :

BS_:

BU_: ECU Dash Gateway

BO_ 256 EngineData: 8 ECU
 SG_ EngineSpeed : 0|16@1+ (0.25,0) [0|16383.75] "rpm" Gateway
 SG_ CoolantTemp : 16|8@1+ (1,-40) [-40|215] "degC" Gateway
 SG_ Running : 24|1@1+ (1,0) [0|1] "" Gateway
 SG_ Gear : 28|4@1+ (1,0) [0|15] "" Gateway

BO_ 257 EngineCmd: 8 Gateway
 SG_ GearRequest : 0|4@1+ (1,0) [0|15] "" ECU
 SG_ IdleTarget : 8|16@1+ (0.25,0) [500|1500] "rpm" ECU

BO_ 2566844926 DashData: 8 Dash
 SG_ Page M : 0|8@1+ (1,0) [0|0] "" Gateway
 SG_ Fuel m1 : 8|8@1+ (0.5,0) [0|100] "%" Gateway
 SG_ Odometer m2 : 8|32@1+ (0.1,0) [0|0] "km" Gateway

CM_ SG_ 256 EngineSpeed "Crankshaft speed";
CM_ SG_ 257 GearRequest "The gear the engine is asked for";
BA_DEF_ BO_ "GenMsgCycleTime" INT 0 10000;
BA_DEF_DEF_ "GenMsgCycleTime" 0;
BA_ "GenMsgCycleTime" BO_ 256 100;
BA_ "GenMsgCycleTime" BO_ 2566844926 500;
VAL_ 256 Gear 0 "P" 1 "R" 2 "N" 3 "D" ;
VAL_ 257 GearRequest 0 "P" 1 "R" 2 "N" 3 "D" ;
"#;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--dbc") {
        print!("{DBC}");
        return Ok(());
    }
    let addr = arg.unwrap_or_else(|| "127.0.0.1:4001".into());
    let listener = TcpListener::bind(&addr).await?;
    println!("slcan adapter on tcp://{}", listener.local_addr()?);
    let gear = Arc::new(Mutex::new(0u8));
    loop {
        let (stream, peer) = listener.accept().await?;
        println!("{peer} connected");
        let gear = Arc::clone(&gear);
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read);
            let mut line = Vec::new();
            let mut open = false;
            let mut tick = tokio::time::interval(Duration::from_millis(100));
            let mut t = 0u32;
            loop {
                tokio::select! {
                    n = lines.read_until(b'\r', &mut line) => {
                        if n.unwrap_or(0) == 0 {
                            println!("{peer} left");
                            return;
                        }
                        let text = String::from_utf8_lossy(&line).trim().to_string();
                        line.clear();
                        let answer: &[u8] = match text.chars().next() {
                            None => continue,
                            Some('O' | 'L') => { open = true; b"\r" }
                            Some('C') => { open = false; b"\r" }
                            Some('t' | 'T') if !open => b"\x07",
                            Some('t' | 'T') => {
                                println!("frame {text}");
                                // EngineCmd: its GearRequest is the gear.
                                if let Some(data) = text.strip_prefix("t1018") {
                                    if let Ok(b) = u8::from_str_radix(&data[..2], 16) {
                                        *gear.lock().unwrap() = b & 0x0F;
                                    }
                                }
                                b"z\r"
                            }
                            Some(_) => b"\r",
                        };
                        if write.write_all(answer).await.is_err() { return; }
                    }
                    _ = tick.tick(), if open => {
                        t += 1;
                        let rpm = 800 + (t % 40) * 50;
                        let raw = rpm * 4;
                        let temp = (85 + (t / 50) % 10) as u8 + 40;
                        let g = *gear.lock().unwrap();
                        let byte3 = 1 | (g << 4);
                        let mut out = format!(
                            "t1008{:02X}{:02X}{temp:02X}{byte3:02X}00000000\r",
                            raw & 0xFF,
                            raw >> 8
                        );
                        if t % 5 == 0 {
                            if t % 10 == 0 {
                                let odo = 123_456u32 + t;
                                let b = odo.to_le_bytes();
                                out.push_str(&format!(
                                    "T18FEF1FE802{:02X}{:02X}{:02X}{:02X}000000\r",
                                    b[0], b[1], b[2], b[3]
                                ));
                            } else {
                                let fuel = 160 - (t / 10 % 100) as u8;
                                out.push_str(&format!("T18FEF1FE801{fuel:02X}000000000000\r"));
                            }
                        }
                        if write.write_all(out.as_bytes()).await.is_err() { return; }
                    }
                }
            }
        });
    }
}
