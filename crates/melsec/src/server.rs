//! A small MELSEC PLC in memory, to test against: it answers batch reads
//! and writes and the model name, in 3E and 4E frames, binary and ASCII,
//! over TCP and UDP on the same port.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::JoinHandle;

use crate::client::{MAX_BITS, MAX_WORDS};
use crate::device::{Device, Series};
use crate::frame::{self, Code, Head, Reader};

/// How many points each device has.
pub const POINTS: u32 = 0x1_0000;

#[derive(Default)]
struct Memory {
    words: HashMap<(Device, u32), u16>,
    bits: HashMap<(Device, u32), bool>,
    name: String,
}

/// A PLC in memory, served until dropped: dropping it closes its
/// connections too, as a PLC that goes away does.
pub struct Server {
    addr: SocketAddr,
    memory: Arc<Mutex<Memory>>,
    tasks: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
    }
}

impl Server {
    /// Serve at `addr` (port 0 for any) as a CPU of `series`: it decides
    /// how X and Y are numbered in ASCII requests.
    pub async fn bind(addr: &str, series: Series) -> std::io::Result<Server> {
        let tcp = TcpListener::bind(addr).await?;
        let addr = tcp.local_addr()?;
        let udp = UdpSocket::bind(addr).await?;
        let memory = Arc::new(Mutex::new(Memory {
            name: "Q03UDVCPU".into(),
            ..Memory::default()
        }));
        let tasks = Arc::new(Mutex::new(Vec::new()));
        let m = memory.clone();
        let t = tasks.clone();
        let tcp_task = tokio::spawn(async move {
            while let Ok((stream, _)) = tcp.accept().await {
                let task = tokio::spawn(serve_tcp(stream, m.clone(), series));
                let mut t = t.lock().unwrap();
                t.retain(|task: &JoinHandle<()>| !task.is_finished());
                t.push(task);
            }
        });
        let m = memory.clone();
        let udp_task = tokio::spawn(async move {
            let mut buf = vec![0u8; 8192];
            while let Ok((n, peer)) = udp.recv_from(&mut buf).await {
                if let Some(answer) = answer(&buf[..n], &m, series) {
                    let _ = udp.send_to(&answer, peer).await;
                }
            }
        });
        tasks.lock().unwrap().extend([tcp_task, udp_task]);
        Ok(Server {
            addr,
            memory,
            tasks,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The model name it gives.
    pub fn set_name(&self, name: &str) {
        self.memory.lock().unwrap().name = name.to_string();
    }

    pub fn set_words(&self, device: Device, number: u32, words: &[u16]) {
        let mut m = self.memory.lock().unwrap();
        for (i, w) in words.iter().enumerate() {
            m.words.insert((device, number + i as u32), *w);
        }
    }

    pub fn words(&self, device: Device, number: u32, count: u32) -> Vec<u16> {
        let m = self.memory.lock().unwrap();
        (0..count)
            .map(|i| m.words.get(&(device, number + i)).copied().unwrap_or(0))
            .collect()
    }

    pub fn set_bits(&self, device: Device, number: u32, bits: &[bool]) {
        let mut m = self.memory.lock().unwrap();
        for (i, b) in bits.iter().enumerate() {
            m.bits.insert((device, number + i as u32), *b);
        }
    }

    pub fn bits(&self, device: Device, number: u32, count: u32) -> Vec<bool> {
        let m = self.memory.lock().unwrap();
        (0..count)
            .map(|i| m.bits.get(&(device, number + i)).copied().unwrap_or(false))
            .collect()
    }
}

async fn serve_tcp(mut stream: TcpStream, memory: Arc<Mutex<Memory>>, series: Series) {
    loop {
        let mut first = [0u8; 2];
        if stream.read_exact(&mut first).await.is_err() {
            return;
        }
        let Some((code, kind, false)) = frame::sniff(first) else {
            return;
        };
        let mut head = vec![0u8; frame::head_len(code, kind)];
        head[..2].copy_from_slice(&first);
        if stream.read_exact(&mut head[2..]).await.is_err() {
            return;
        }
        let Ok(len) = frame::declared_len(code, &head) else {
            return;
        };
        let at = head.len();
        head.resize(at + len, 0);
        if stream.read_exact(&mut head[at..]).await.is_err() {
            return;
        }
        match answer(&head, &memory, series) {
            Some(answer) => {
                if stream.write_all(&answer).await.is_err() {
                    return;
                }
            }
            None => return,
        }
    }
}

/// The answer to a whole request, or none for one that does not parse.
fn answer(request: &[u8], memory: &Mutex<Memory>, series: Series) -> Option<Vec<u8>> {
    let code = frame::sniff([*request.first()?, *request.get(1)?])?.0;
    let (head, false, rest) = frame::parse(code, request).ok()? else {
        return None;
    };
    let mut r = Reader::new(code, rest);
    let _timer = r.word().ok()?;
    let command = r.word().ok()?;
    let sub = r.word().ok()?;
    let mut m = memory.lock().unwrap();
    let result = match command {
        frame::READ => read(&mut r, sub, &m, series),
        frame::WRITE => write(&mut r, sub, &mut m, series).map(|()| Reply::None),
        frame::TYPE_NAME => Ok(Reply::Name(format!("{:<16}", m.name), 0x4800)),
        _ => Err(0xC059),
    };
    Some(reply(code, head, command, sub, result))
}

enum Reply {
    None,
    Words(Vec<u16>),
    Bits(Vec<bool>),
    Name(String, u16),
}

/// The device and points a batch request names, checked.
fn spot(r: &mut Reader<'_>, sub: u16, series: Series) -> Result<(Device, u32, u32, bool), u16> {
    let extended = sub & 2 != 0;
    let bits = sub & 1 != 0;
    let series = if extended { Series::IqR } else { series };
    let (device, number) = r.device(series).map_err(|_| 0xC05B_u16)?;
    let points = u32::from(r.word().map_err(|_| 0xC061_u16)?);
    if bits && !device.is_bit() {
        return Err(0xC05C);
    }
    let most = if bits { MAX_BITS } else { MAX_WORDS };
    if points == 0 || points > most {
        return Err(0xC051);
    }
    let span = if device.is_bit() && !bits {
        points * 16
    } else {
        points
    };
    if number + span > POINTS {
        return Err(0xC056);
    }
    Ok((device, number, points, bits))
}

fn read(r: &mut Reader<'_>, sub: u16, m: &Memory, series: Series) -> Result<Reply, u16> {
    let (device, number, points, bits) = spot(r, sub, series)?;
    let bit = |n: u32| m.bits.get(&(device, n)).copied().unwrap_or(false);
    Ok(if bits {
        Reply::Bits((0..points).map(|i| bit(number + i)).collect())
    } else if device.is_bit() {
        Reply::Words(
            (0..points)
                .map(|w| {
                    (0..16).fold(0u16, |acc, b| {
                        acc | u16::from(bit(number + w * 16 + b)) << b
                    })
                })
                .collect(),
        )
    } else {
        Reply::Words(
            (0..points)
                .map(|i| m.words.get(&(device, number + i)).copied().unwrap_or(0))
                .collect(),
        )
    })
}

fn write(r: &mut Reader<'_>, sub: u16, m: &mut Memory, series: Series) -> Result<(), u16> {
    let (device, number, points, bits) = spot(r, sub, series)?;
    if bits {
        let values = r.bits(points as usize).map_err(|_| 0xC061_u16)?;
        if r.remaining() != 0 {
            return Err(0xC061);
        }
        for (i, b) in values.into_iter().enumerate() {
            m.bits.insert((device, number + i as u32), b);
        }
        return Ok(());
    }
    let words = r.words(points as usize).map_err(|_| 0xC061_u16)?;
    if r.remaining() != 0 {
        return Err(0xC061);
    }
    for (i, w) in words.into_iter().enumerate() {
        let i = i as u32;
        if device.is_bit() {
            for b in 0..16 {
                m.bits
                    .insert((device, number + i * 16 + b), w >> b & 1 == 1);
            }
        } else {
            m.words.insert((device, number + i), w);
        }
    }
    Ok(())
}

fn reply(code: Code, head: Head, command: u16, sub: u16, result: Result<Reply, u16>) -> Vec<u8> {
    frame::build(code, head, true, |w| match result {
        Ok(reply) => {
            w.word(0);
            match reply {
                Reply::None => {}
                Reply::Words(words) => w.words(&words),
                Reply::Bits(bits) => w.bits(&bits),
                Reply::Name(name, model) => {
                    w.buf.extend(name.bytes().take(16));
                    w.word(model);
                }
            }
        }
        Err(end) => {
            // The end code, then where the refused request came from.
            w.word(end);
            w.byte(head.target.network);
            w.byte(head.target.station);
            w.word(head.target.module_io);
            w.byte(head.target.multidrop);
            w.word(command);
            w.word(sub);
        }
    })
}
