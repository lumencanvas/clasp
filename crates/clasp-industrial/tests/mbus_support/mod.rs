//! A simulated wired M-Bus behind a TCP gateway, for the M-Bus tests and
//! examples/mbus_sim.rs: meters that answer a link reset, a selection by
//! secondary address and `REQ_UD2` as wired meters do, keep their frame
//! count bit, send their data in one or more telegrams, and collide when
//! two answer at once.
//!
//! - Primary 1, 12345678 KAM, heat: energy (kWh), volume (l), power (W),
//!   volume flow (l/h), flow and return temperature, temperature
//!   difference, operating hours, clock, storage 1 energy and date, the
//!   maximum power, error flags. Its energy counts up with each readout.
//! - Primary 2, 87654321 ZRI, water: volume as BCD and the clock in its
//!   first telegram, storage 1 volume and date in a second.
//! - Primary 3, 11223344 ELS, gas, status "temporary error": a volume, a
//!   BCD error code and a record the meter flags.
//! - 0 (unset), 55667788 SEN, heat in GJ, reached only by secondary
//!   address.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Heat,
    Water,
    Faulty,
    Gigajoules,
}

#[derive(Clone, Debug)]
pub struct Meter {
    pub primary: u8,
    pub id: u32,
    pub manufacturer: [u8; 3],
    pub version: u8,
    pub medium: u8,
    pub status: u8,
    pub model: Model,
    /// Readouts so far, which the heat meter's energy counts.
    pub reads: u32,
    /// The telegram sent last, and the FCB it went with.
    part: usize,
    fcb: Option<bool>,
    access: u8,
    selected: bool,
}

impl Meter {
    pub fn new(primary: u8, id: u32, manufacturer: &[u8; 3], medium: u8, model: Model) -> Meter {
        Meter {
            primary,
            id,
            manufacturer: *manufacturer,
            version: 1,
            medium,
            status: if model == Model::Faulty { 0x10 } else { 0 },
            model,
            reads: 0,
            part: 0,
            fcb: None,
            access: 0,
            selected: false,
        }
    }

    /// Whether a selection by secondary address has this meter now.
    pub fn is_selected(&self) -> bool {
        self.selected
    }

    /// The records of each telegram, a telegram followed by more ending
    /// with `1F`.
    fn telegrams(&self) -> Vec<Vec<u8>> {
        let n = self.reads;
        match self.model {
            Model::Heat => {
                let mut r = Vec::new();
                r.extend([0x0C, 0x78]);
                r.extend(bcd(self.id + 1));
                r.extend([0x04, 0x06]);
                r.extend((12_345 + n).to_le_bytes());
                r.extend([0x04, 0x13]);
                r.extend((456_789u32 + 10 * n).to_le_bytes());
                r.extend([0x04, 0x2B]);
                r.extend(12_500u32.to_le_bytes());
                r.extend([0x02, 0x3B]);
                r.extend(850u16.to_le_bytes());
                r.extend([0x02, 0x59]);
                r.extend(7015u16.to_le_bytes());
                r.extend([0x02, 0x5D]);
                r.extend(4520u16.to_le_bytes());
                r.extend([0x02, 0x61]);
                r.extend(2495u16.to_le_bytes());
                r.extend([0x04, 0x26]);
                r.extend(8760u32.to_le_bytes());
                r.extend([0x04, 0x6D]);
                r.extend(type_f(2026, 12, 28, 14, 30));
                r.extend([0x44, 0x06]);
                r.extend(12_000u32.to_le_bytes());
                r.extend([0x42, 0x6C]);
                r.extend(type_g(2026, 12, 1));
                r.extend([0x14, 0x2B]);
                r.extend(18_000u32.to_le_bytes());
                r.extend([0x01, 0xFD, 0x17, 0x00]);
                vec![r]
            }
            Model::Water => {
                let mut first = Vec::new();
                first.extend([0x0C, 0x13]);
                first.extend(bcd(123_456 + n));
                first.extend([0x04, 0x6D]);
                first.extend(type_f(2026, 12, 28, 14, 31));
                first.push(0x1F);
                let mut second = Vec::new();
                second.extend([0x4C, 0x13]);
                second.extend(bcd(120_000));
                second.extend([0x42, 0x6C]);
                second.extend(type_g(2026, 12, 1));
                vec![first, second]
            }
            Model::Faulty => {
                let mut r = Vec::new();
                r.extend([0x04, 0x13]);
                r.extend(99_000u32.to_le_bytes());
                // Energy as BCD with digits that are not 0 to 9: an error code.
                r.extend([0x0C, 0x06, 0xEE, 0xEE, 0xEE, 0xEE]);
                // Flow temperature flagged "data error" (VIFE 18).
                r.extend([0x02, 0xD9, 0x18]);
                r.extend(5000u16.to_le_bytes());
                vec![r]
            }
            Model::Gigajoules => {
                let mut r = Vec::new();
                // FB 08: energy in 0.1 GJ (EN 13757-3, the FB table).
                r.extend([0x04, 0xFB, 0x08]);
                r.extend(36u32.to_le_bytes());
                vec![r]
            }
        }
    }

    fn frame(&mut self, part: usize) -> Vec<u8> {
        let telegrams = self.telegrams();
        let records = &telegrams[part % telegrams.len()];
        self.access = self.access.wrapping_add(1);
        let mut data = Vec::new();
        data.extend(bcd(self.id));
        data.extend(manufacturer_code(self.manufacturer).to_le_bytes());
        data.extend([self.version, self.medium, self.access, self.status, 0, 0]);
        data.extend(records);
        long(0x08, self.primary, 0x72, &data)
    }

    /// The answer to `REQ_UD2` with frame count bit `fcb`: the next
    /// telegram, or the last one again when the bit did not toggle.
    fn respond(&mut self, fcb: bool) -> Vec<u8> {
        let count = self.telegrams().len();
        let part = match self.fcb {
            Some(last) if last == fcb => self.part,
            Some(_) => (self.part + 1) % count,
            None => 0,
        };
        // The first request after a reset starts a readout.
        if self.fcb.is_none() {
            self.reads += 1;
        }
        self.part = part;
        self.fcb = Some(fcb);
        self.frame(part)
    }

    fn reset(&mut self) {
        self.fcb = None;
        self.part = 0;
    }

    /// Every telegram of one readout, as frames.
    pub fn readout(&mut self) -> Vec<Vec<u8>> {
        self.reset();
        let count = self.telegrams().len();
        (0..count).map(|i| self.respond(i % 2 == 0)).collect()
    }

    fn matches(&self, pattern: &[u8]) -> bool {
        let [i0, i1, i2, i3, m0, m1, version, medium] = pattern else {
            return false;
        };
        let id = bcd(self.id);
        let digits_match = [*i0, *i1, *i2, *i3].iter().zip(id).all(|(want, have)| {
            let high = (want >> 4 == 0x0F) || (want >> 4 == have >> 4);
            let low = (want & 0x0F == 0x0F) || (want & 0x0F == have & 0x0F);
            high && low
        });
        let man = u16::from_le_bytes([*m0, *m1]);
        digits_match
            && (man == 0xFFFF || man == manufacturer_code(self.manufacturer))
            && (*version == 0xFF || *version == self.version)
            && (*medium == 0xFF || *medium == self.medium)
    }
}

/// The bus: its meters, and whether the converter echoes what is sent.
#[derive(Default)]
pub struct Line {
    pub meters: Vec<Meter>,
    pub echo: bool,
    /// Every request, as hex, for the tests.
    pub heard: Vec<String>,
}

impl Line {
    /// The four meters above.
    pub fn standard() -> Line {
        Line {
            meters: vec![
                Meter::new(1, 12_345_678, b"KAM", 0x04, Model::Heat),
                Meter::new(2, 87_654_321, b"ZRI", 0x07, Model::Water),
                Meter::new(3, 11_223_344, b"ELS", 0x03, Model::Faulty),
                Meter::new(0, 55_667_788, b"SEN", 0x04, Model::Gigajoules),
            ],
            echo: false,
            heard: Vec::new(),
        }
    }

    /// What the bus answers `frame`: nothing, one meter's reply, or
    /// several at once (garbled).
    fn answer(&mut self, frame: &[u8]) -> Vec<u8> {
        self.heard.push(hex(frame));
        let mut replies: Vec<Vec<u8>> = Vec::new();
        match frame {
            // SND_NKE
            [0x10, c, a, _, 0x16] if c & 0x4F == 0x40 => {
                if *a == 0xFD {
                    for m in &mut self.meters {
                        m.selected = false;
                    }
                } else {
                    for m in self.meters.iter_mut().filter(|m| reached(m, *a)) {
                        m.reset();
                        replies.push(vec![0xE5]);
                    }
                }
            }
            // REQ_UD2
            [0x10, c, a, _, 0x16] if c & 0x4F == 0x4B => {
                let fcb = c & 0x20 != 0;
                for m in self.meters.iter_mut().filter(|m| reached(m, *a)) {
                    replies.push(m.respond(fcb));
                }
            }
            // SND_UD, CI 52: select by secondary address
            [0x68, l, _, 0x68, c, 0xFD, 0x52, rest @ ..] if c & 0x4F == 0x43 && *l == 11 => {
                let pattern = &rest[..8];
                for m in &mut self.meters {
                    m.selected = m.matches(pattern);
                    if m.selected {
                        m.reset();
                        replies.push(vec![0xE5]);
                    }
                }
            }
            _ => {}
        }
        match replies.len() {
            0 => Vec::new(),
            1 => replies.remove(0),
            // Two meters at once: the bytes overlap into noise.
            _ => replies.concat(),
        }
    }
}

/// Whether a request to primary address `a` reaches meter `m`.
fn reached(m: &Meter, a: u8) -> bool {
    match a {
        0xFD => m.selected,
        0xFE => true,
        0xFF => false,
        a => m.primary == a,
    }
}

/// Serve the bus on `listener` until the returned handle is aborted: one
/// master at a time, as ser2net and most M-Bus gateways have it, so a
/// second connection is closed at once.
pub fn serve(listener: TcpListener, line: Arc<Mutex<Line>>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let talking = talk(stream, Arc::clone(&line));
            tokio::pin!(talking);
            loop {
                tokio::select! {
                    biased;
                    _ = &mut talking => break,
                    other = listener.accept() => drop(other),
                }
            }
        }
    })
}

async fn talk(mut stream: TcpStream, line: Arc<Mutex<Line>>) {
    stream.set_nodelay(true).ok();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let n = match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
        while let Some(len) = frame_len(&buf) {
            let frame: Vec<u8> = buf.drain(..len).collect();
            let (reply, echo) = {
                let mut line = line.lock().unwrap();
                (line.answer(&frame), line.echo)
            };
            if echo && stream.write_all(&frame).await.is_err() {
                return;
            }
            if !reply.is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
                if stream.write_all(&reply).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// The length of the frame at the start of `buf`, once it has all come;
/// junk in front of a frame is dropped.
fn frame_len(buf: &[u8]) -> Option<usize> {
    match buf.first()? {
        0x10 => (buf.len() >= 5).then_some(5),
        0x68 => {
            let l = usize::from(*buf.get(1)?);
            (buf.len() >= l + 6).then_some(l + 6)
        }
        _ => Some(1),
    }
}

/// A long frame.
pub fn long(c: u8, a: u8, ci: u8, data: &[u8]) -> Vec<u8> {
    let l = (data.len() + 3) as u8;
    let mut out = vec![0x68, l, l, 0x68, c, a, ci];
    out.extend_from_slice(data);
    let sum = out[4..].iter().fold(0u8, |s, b| s.wrapping_add(*b));
    out.extend([sum, 0x16]);
    out
}

/// Eight decimal digits as BCD, least significant byte first.
pub fn bcd(n: u32) -> [u8; 4] {
    let mut out = [0u8; 4];
    let mut n = n;
    for byte in &mut out {
        let low = (n % 10) as u8;
        n /= 10;
        let high = (n % 10) as u8;
        n /= 10;
        *byte = (high << 4) | low;
    }
    out
}

/// Three letters as the 16-bit manufacturer code.
pub fn manufacturer_code(l: [u8; 3]) -> u16 {
    l.iter()
        .fold(0u16, |code, &c| (code << 5) | u16::from(c - 64))
}

/// A date and time, data type F.
pub fn type_f(year: u16, month: u8, day: u8, hour: u8, minute: u8) -> [u8; 4] {
    let y = (year - 2000) as u8;
    [
        minute & 0x3F,
        hour & 0x1F,
        (day & 0x1F) | ((y & 0x07) << 5),
        (month & 0x0F) | ((y >> 3) << 4),
    ]
}

/// A date, data type G.
pub fn type_g(year: u16, month: u8, day: u8) -> [u8; 2] {
    let y = (year - 2000) as u8;
    [
        (day & 0x1F) | ((y & 0x07) << 5),
        (month & 0x0F) | ((y >> 3) << 4),
    ]
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
