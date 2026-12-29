//! A Modbus TCP device to try the gateway on, without hardware.
//!
//! ```sh
//! cargo run -p clasp-industrial --example modbus_sim -- 127.0.0.1:5020
//! ```
//!
//! What it holds (Modicon numbers):
//!
//! - `40001` a counter, one more each second;
//! - `40002`, `40003` a temperature, float32, swinging between 18 and 26;
//! - `40004` a level in tenths of a percent (0 to 1000);
//! - `40005` status bits: bit 0 running (follows the run command), bit 2
//!   door open, every other 15 s;
//! - `40011` a setpoint, written by clients;
//! - `00001` a run command, on at start, `00002` a lamp;
//! - registers and coils from 100 up refuse, as a missing register does.

use std::collections::HashMap;
use std::future::Ready;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_modbus::{ExceptionCode, Request, Response};

const SIZE: u16 = 100;

#[derive(Clone, Default)]
struct Device {
    registers: Arc<Mutex<HashMap<u16, u16>>>,
    coils: Arc<Mutex<HashMap<u16, bool>>>,
}

impl tokio_modbus::server::Service for Device {
    type Request = Request<'static>;
    type Response = Response;
    type Exception = ExceptionCode;
    type Future = Ready<Result<Response, ExceptionCode>>;

    fn call(&self, request: Request<'static>) -> Self::Future {
        let inside = |at: u16, n: usize| usize::from(at) + n <= usize::from(SIZE);
        let mut registers = self.registers.lock().unwrap();
        let mut coils = self.coils.lock().unwrap();
        let word = |r: &HashMap<u16, u16>, a: u16| *r.get(&a).unwrap_or(&0);
        let answer = match request {
            Request::ReadHoldingRegisters(at, n) | Request::ReadInputRegisters(at, n)
                if inside(at, n.into()) =>
            {
                Ok(Response::ReadHoldingRegisters(
                    (at..at + n).map(|a| word(&registers, a)).collect(),
                ))
            }
            Request::ReadCoils(at, n) | Request::ReadDiscreteInputs(at, n)
                if inside(at, n.into()) =>
            {
                Ok(Response::ReadCoils(
                    (at..at + n)
                        .map(|a| *coils.get(&a).unwrap_or(&false))
                        .collect(),
                ))
            }
            Request::WriteSingleRegister(at, w) if inside(at, 1) => {
                registers.insert(at, w);
                println!("wrote register {} = {w}", 40001 + u32::from(at));
                Ok(Response::WriteSingleRegister(at, w))
            }
            Request::WriteMultipleRegisters(at, words) if inside(at, words.len()) => {
                for (i, w) in words.iter().enumerate() {
                    registers.insert(at + i as u16, *w);
                }
                println!(
                    "wrote {} registers from {}",
                    words.len(),
                    40001 + u32::from(at)
                );
                Ok(Response::WriteMultipleRegisters(at, words.len() as u16))
            }
            Request::WriteSingleCoil(at, on) if inside(at, 1) => {
                coils.insert(at, on);
                println!("wrote coil {} = {on}", u32::from(at) + 1);
                Ok(Response::WriteSingleCoil(at, on))
            }
            Request::MaskWriteRegister(at, and, or) if inside(at, 1) => {
                let w = registers.entry(at).or_insert(0);
                *w = (*w & and) | (or & !and);
                Ok(Response::MaskWriteRegister(at, and, or))
            }
            Request::ReadHoldingRegisters(..)
            | Request::ReadInputRegisters(..)
            | Request::ReadCoils(..)
            | Request::ReadDiscreteInputs(..)
            | Request::WriteSingleRegister(..)
            | Request::WriteMultipleRegisters(..)
            | Request::WriteSingleCoil(..)
            | Request::MaskWriteRegister(..) => Err(ExceptionCode::IllegalDataAddress),
            _ => Err(ExceptionCode::IllegalFunction),
        };
        std::future::ready(answer)
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:5020".into());
    let listener = TcpListener::bind(&addr).await?;
    println!("Modbus device on {addr}");
    let device = Device::default();
    {
        let mut registers = device.registers.lock().unwrap();
        registers.insert(4, 0b001);
        registers.insert(10, 500);
        device.coils.lock().unwrap().insert(0, true);
    }

    let ticking = device.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut t: f32 = 0.0;
        loop {
            tick.tick().await;
            t += 1.0;
            let mut r = ticking.registers.lock().unwrap();
            let count = r.get(&0).copied().unwrap_or(0).wrapping_add(1);
            r.insert(0, count);
            let temp = (22.0 + 4.0 * (t / 20.0).sin()).to_be_bytes();
            r.insert(1, u16::from_be_bytes([temp[0], temp[1]]));
            r.insert(2, u16::from_be_bytes([temp[2], temp[3]]));
            r.insert(3, ((t * 7.0) as u16) % 1001);
            let door = if (t as u32 / 15) % 2 == 1 { 0b100 } else { 0 };
            let running = u16::from(*ticking.coils.lock().unwrap().get(&0).unwrap_or(&false));
            r.insert(4, door | running);
        }
    });

    let server = tokio_modbus::server::tcp::Server::new(listener);
    let on_connected = move |stream, socket_addr| {
        let device = device.clone();
        async move {
            println!("client {socket_addr}");
            tokio_modbus::server::tcp::accept_tcp_connection(stream, socket_addr, move |_| {
                Ok(Some(device.clone()))
            })
        }
    };
    server
        .serve(&on_connected, |e| eprintln!("connection ended: {e}"))
        .await
}
