//! A KNX IP interface with a small bus behind it, to try the KNX gateway
//! on, at 127.0.0.1:3671 unless an address is given. Tunnelling clients
//! connect over UDP or TCP.
//!
//! ```text
//! cargo run -p clasp-industrial --example knx_sim --features knx [ADDR]
//! clasp bridge -b knx --addr 127.0.0.1 -o writes=true -o 'points=[{"name":"temp","source":"3/0/1 9.001"},{"name":"kitchen","source":"1/1/1 1.001","access":"readwrite"}]'
//! ```
//!
//! Group addresses: 1/1/1 kitchen light (1.001) with its status on 1/1/2,
//! 1/2/1 dimmer (5.001) with its status on 1/2/2, 3/0/1 room temperature
//! (9.001, drifts), 3/0/2 setpoint (9.001), 4/0/1 motion (1.002, every
//! 7 seconds). A write to a light or dimmer is answered on its status
//! address, as an actuator does. Reads are answered from what is held.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use knust::protocol::address::{Address, RawGroupAddress};
use knust::protocol::dpt::DptType;
use knust::protocol::telegram::{Telegram, TelegramType};
use knust::transport::TunnelServer;
use knust::IndividualAddress;

type Held = Arc<Mutex<HashMap<RawGroupAddress, Vec<u8>>>>;

fn ga(text: &str) -> RawGroupAddress {
    text.parse().expect("a group address")
}

async fn send(server: &TunnelServer, held: &Held, to: &str, payload: Vec<u8>, kind: TelegramType) {
    let to = ga(to);
    held.lock().unwrap().insert(to, payload.clone());
    let compact = payload.len() == 1 && payload[0] < 64 && kind == TelegramType::GroupValueWrite;
    let mut t = Telegram::group_write(to, payload);
    t.telegram_type = kind;
    t.compact_payload = compact;
    t.source = IndividualAddress::new(1, 1, 10);
    let _ = server.send(t).await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr: SocketAddr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:3671".into())
        .parse()?;
    let server = TunnelServer::bind(addr, IndividualAddress::new(1, 1, 240)).await?;
    println!("KNX IP interface on {}", server.local_addr());
    let held: Held = Arc::new(Mutex::new(HashMap::new()));
    let temp = DptType::from_number(9, 1).expect("9.001");
    for (at, bytes) in [
        ("1/1/1", vec![0]),
        ("1/1/2", vec![0]),
        ("1/2/1", vec![0]),
        ("1/2/2", vec![0]),
        ("3/0/1", temp.parse("21.5")?),
        ("3/0/2", temp.parse("21")?),
        ("4/0/1", vec![0]),
    ] {
        held.lock().unwrap().insert(ga(at), bytes);
    }

    // Answer reads, and act on writes as the actuators would.
    let (answers, by_answers) = (Arc::clone(&server), Arc::clone(&held));
    let mut heard = server.subscribe();
    tokio::spawn(async move {
        while let Ok(t) = heard.recv().await {
            let Address::Group(to) = t.destination else {
                continue;
            };
            match t.telegram_type {
                TelegramType::GroupValueRead => {
                    let value = by_answers.lock().unwrap().get(&to).cloned();
                    if let Some(v) = value {
                        send(
                            &answers,
                            &by_answers,
                            &to.to_string(),
                            v,
                            TelegramType::GroupValueResponse,
                        )
                        .await;
                    }
                }
                TelegramType::GroupValueWrite => {
                    println!("write {to} {:02X?}", t.payload);
                    by_answers.lock().unwrap().insert(to, t.payload.clone());
                    let status = match to.to_string().as_str() {
                        "1/1/1" => Some("1/1/2"),
                        "1/2/1" => Some("1/2/2"),
                        _ => None,
                    };
                    if let Some(status) = status {
                        send(
                            &answers,
                            &by_answers,
                            status,
                            t.payload.clone(),
                            TelegramType::GroupValueWrite,
                        )
                        .await;
                    }
                }
                _ => {}
            }
        }
    });

    // The room warms and cools; someone walks past now and then.
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    for n in 0u64.. {
        tick.tick().await;
        if n % 5 == 0 {
            let degrees = 21.5 + ((n as f64) / 20.0).sin() * 1.5;
            let bytes = temp.parse(&format!("{degrees:.2}"))?;
            send(
                &server,
                &held,
                "3/0/1",
                bytes,
                TelegramType::GroupValueWrite,
            )
            .await;
        }
        if n % 7 == 0 {
            let moving = (n / 7) % 2 == 0;
            send(
                &server,
                &held,
                "4/0/1",
                vec![moving as u8],
                TelegramType::GroupValueWrite,
            )
            .await;
        }
    }
    Ok(())
}
