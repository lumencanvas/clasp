//! A simulated CANopen bus behind an slcan adapter on a TCP serial server:
//! node 5 an I/O module (CiA 401) that starts itself, sends its inputs
//! and analog inputs in a PDO every 100 ms and its heartbeat every
//! 200 ms, loops its outputs back to its inputs and sends an emergency
//! when its analog output goes over 1000; node 6 a drive (CiA 402) that
//! waits in pre-operational for a start, sends no heartbeat, and sends its
//! statusword and position in a PDO on each SYNC. Both answer SDO,
//! expedited and segmented.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// Node 5's EDS file, in part.
pub const EDS_IO: &str = "\
[DeviceInfo]
VendorName=Sim Works
ProductName=SIM-IO 8

[1000]
ParameterName=Device type
ObjectType=0x7
DataType=0x0007
AccessType=ro

[6000]
ParameterName=Read input 8 bit
ObjectType=0x8
SubNumber=2

[6000sub0]
ParameterName=Number of entries
DataType=0x0005
AccessType=ro

[6000sub1]
ParameterName=Inputs 1 to 8
DataType=0x0005
AccessType=ro
PDOMapping=1

[6200]
ParameterName=Write output 8 bit
ObjectType=0x8

[6200sub1]
ParameterName=Outputs 1 to 8
DataType=0x0005
AccessType=rw
PDOMapping=1

[6401]
ParameterName=Read analog input 16 bit
ObjectType=0x8

[6401sub1]
ParameterName=Input 1
DataType=0x0003
AccessType=ro
PDOMapping=1

[6401sub2]
ParameterName=Input 2
DataType=0x0003
AccessType=ro
PDOMapping=1

[6411]
ParameterName=Write analog output 16 bit
ObjectType=0x8

[6411sub1]
ParameterName=Output 1
DataType=0x0003
AccessType=rw

[2000]
ParameterName=Uptime
DataType=0x0007
AccessType=ro

[2001]
ParameterName=Supply voltage
DataType=0x0008
AccessType=ro

[2002]
ParameterName=Location
DataType=0x0009
AccessType=rw
";

#[derive(Clone, Debug)]
pub struct Object {
    pub data: Vec<u8>,
    pub write: bool,
    /// A string: any length is taken.
    pub text: bool,
}

pub struct Tpdo {
    pub on_sync: bool,
    pub every_ms: u64,
    since: u64,
}

pub struct Node {
    pub id: u8,
    pub state: u8,
    pub dict: BTreeMap<(u16, u8), Object>,
    pub tpdos: Vec<Tpdo>,
    since_beat: u64,
    upload: Option<(Vec<u8>, usize, bool)>,
    download: Option<(u16, u8, Vec<u8>, bool)>,
    /// Answers nothing and sends nothing, as if unplugged.
    pub gone: bool,
    /// Wants starting (NMT) rather than starting itself.
    pub waits: bool,
}

fn int(data: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    word[..data.len().min(8)].copy_from_slice(&data[..data.len().min(8)]);
    let v = i64::from_le_bytes(word);
    let shift = 64 - 8 * data.len().min(8) as u32;
    if shift == 64 {
        0
    } else {
        (v << shift) >> shift
    }
}

impl Node {
    fn put(&mut self, index: u16, sub: u8, data: Vec<u8>, write: bool) {
        self.dict.insert(
            (index, sub),
            Object {
                data,
                write,
                text: false,
            },
        );
    }

    fn put_text(&mut self, index: u16, text: &str, write: bool) {
        self.dict.insert(
            (index, 0),
            Object {
                data: text.as_bytes().to_vec(),
                write,
                text: true,
            },
        );
    }

    pub fn get(&self, index: u16, sub: u8) -> i64 {
        self.dict.get(&(index, sub)).map_or(0, |o| int(&o.data))
    }

    fn set(&mut self, index: u16, sub: u8, v: i64) {
        if let Some(o) = self.dict.get_mut(&(index, sub)) {
            let n = o.data.len();
            o.data = v.to_le_bytes()[..n].to_vec();
        }
    }

    fn new(id: u8) -> Node {
        Node {
            id,
            state: 0x7F,
            dict: BTreeMap::new(),
            tpdos: Vec::new(),
            since_beat: 0,
            upload: None,
            download: None,
            gone: false,
            waits: false,
        }
    }

    fn identity(
        &mut self,
        device_type: u32,
        name: &str,
        product: u32,
        serial: u32,
        heartbeat: u16,
    ) {
        self.put(0x1000, 0, device_type.to_le_bytes().to_vec(), false);
        self.put(0x1001, 0, vec![0], false);
        self.put_text(0x1008, name, false);
        self.put_text(0x1009, "B", false);
        self.put_text(0x100A, "2.3.1", false);
        self.put(0x1017, 0, heartbeat.to_le_bytes().to_vec(), true);
        self.put(0x1018, 0, vec![4], false);
        self.put(0x1018, 1, 0x0ABCu32.to_le_bytes().to_vec(), false);
        self.put(0x1018, 2, product.to_le_bytes().to_vec(), false);
        self.put(0x1018, 3, 0x0001_0002u32.to_le_bytes().to_vec(), false);
        self.put(0x1018, 4, serial.to_le_bytes().to_vec(), false);
    }

    /// TPDO `n`: its COB-ID and what it maps, as (index, sub, bits).
    fn tpdo(&mut self, n: u16, cob_id: u32, kind: u8, map: &[(u16, u8, u8)], every_ms: u64) {
        self.put(0x1800 + n, 0, vec![5], false);
        self.put(0x1800 + n, 1, cob_id.to_le_bytes().to_vec(), true);
        self.put(0x1800 + n, 2, vec![kind], true);
        self.put(
            0x1800 + n,
            5,
            (every_ms as u16).to_le_bytes().to_vec(),
            true,
        );
        self.put(0x1A00 + n, 0, vec![map.len() as u8], true);
        for (i, (index, sub, bits)) in map.iter().enumerate() {
            let entry = (u32::from(*index) << 16) | (u32::from(*sub) << 8) | u32::from(*bits);
            self.put(0x1A00 + n, i as u8 + 1, entry.to_le_bytes().to_vec(), true);
        }
        self.tpdos.push(Tpdo {
            on_sync: kind <= 240,
            every_ms,
            since: 0,
        });
    }

    /// The frame of TPDO `n`, from its mapping now.
    fn tpdo_frame(&self, n: u16) -> Option<(u32, Vec<u8>)> {
        let cob = self.get(0x1800 + n, 1) as u32;
        if cob & 0x8000_0000 != 0 {
            return None;
        }
        let count = self.get(0x1A00 + n, 0) as u8;
        let mut bits = 0u64;
        let mut at = 0u32;
        for sub in 1..=count {
            let entry = self.get(0x1A00 + n, sub) as u32;
            let (index, s, len) = ((entry >> 16) as u16, (entry >> 8) as u8, entry as u8);
            let v = self.get(index, s) as u64 & ((1u64 << len) - 1);
            bits |= v << at;
            at += u32::from(len);
        }
        let bytes = (at as usize).div_ceil(8);
        Some((cob & 0x7FF, bits.to_le_bytes()[..bytes].to_vec()))
    }

    fn abort(index: u16, sub: u8, code: u32) -> Vec<u8> {
        let [i0, i1] = index.to_le_bytes();
        let c = code.to_le_bytes();
        vec![0x80, i0, i1, sub, c[0], c[1], c[2], c[3]]
    }

    /// The answer to an SDO request, if any.
    fn sdo(&mut self, req: &[u8], wrote: &mut Vec<(u16, u8)>) -> Option<Vec<u8>> {
        if req.len() < 8 {
            return None;
        }
        let index = u16::from_le_bytes([req[1], req[2]]);
        let sub = req[3];
        let echo = |cmd: u8| {
            let mut a = vec![cmd, req[1], req[2], sub, 0, 0, 0, 0];
            a.truncate(8);
            a
        };
        match req[0] >> 5 {
            2 => {
                let Some(obj) = self.dict.get(&(index, sub)) else {
                    let code = if self.dict.keys().any(|(i, _)| *i == index) {
                        0x0609_0011
                    } else {
                        0x0602_0000
                    };
                    return Some(Self::abort(index, sub, code));
                };
                let data = obj.data.clone();
                if data.len() <= 4 && !data.is_empty() {
                    let mut a = echo(0x43 | (((4 - data.len()) as u8) << 2));
                    a[4..4 + data.len()].copy_from_slice(&data);
                    return Some(a);
                }
                let mut a = echo(0x41);
                a[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
                self.upload = Some((data, 0, false));
                Some(a)
            }
            3 => {
                let (data, at, toggle) = self.upload.take()?;
                if (req[0] & 0x10 != 0) != toggle {
                    return Some(Self::abort(0, 0, 0x0503_0000));
                }
                let chunk = &data[at..(at + 7).min(data.len())];
                let last = at + chunk.len() >= data.len();
                let mut a = vec![0u8; 8];
                a[0] = (u8::from(toggle) << 4) | (((7 - chunk.len()) as u8) << 1) | u8::from(last);
                a[1..1 + chunk.len()].copy_from_slice(chunk);
                if !last {
                    self.upload = Some((data.clone(), at + chunk.len(), !toggle));
                }
                Some(a)
            }
            1 => {
                let Some(obj) = self.dict.get(&(index, sub)) else {
                    return Some(Self::abort(index, sub, 0x0602_0000));
                };
                if !obj.write {
                    return Some(Self::abort(index, sub, 0x0601_0002));
                }
                if req[0] & 0x02 != 0 {
                    let n = if req[0] & 0x01 != 0 {
                        usize::from((req[0] >> 2) & 0x03)
                    } else {
                        0
                    };
                    let data = req[4..8 - n].to_vec();
                    if let Some(code) = self.store(index, sub, data, wrote) {
                        return Some(Self::abort(index, sub, code));
                    }
                    return Some(echo(0x60));
                }
                self.download = Some((index, sub, Vec::new(), false));
                Some(echo(0x60))
            }
            0 => {
                let (index, sub, mut data, toggle) = self.download.take()?;
                if (req[0] & 0x10 != 0) != toggle {
                    return Some(Self::abort(index, sub, 0x0503_0000));
                }
                let n = usize::from((req[0] >> 1) & 0x07);
                data.extend_from_slice(&req[1..8 - n]);
                let a = vec![0x20 | (u8::from(toggle) << 4), 0, 0, 0, 0, 0, 0, 0];
                if req[0] & 0x01 != 0 {
                    if let Some(code) = self.store(index, sub, data, wrote) {
                        return Some(Self::abort(index, sub, code));
                    }
                } else {
                    self.download = Some((index, sub, data, !toggle));
                }
                Some(a)
            }
            4 => {
                self.upload = None;
                self.download = None;
                None
            }
            _ => Some(Self::abort(index, sub, 0x0504_0001)),
        }
    }

    /// A value downloaded: an abort code if it does not fit.
    fn store(
        &mut self,
        index: u16,
        sub: u8,
        data: Vec<u8>,
        wrote: &mut Vec<(u16, u8)>,
    ) -> Option<u32> {
        let obj = self.dict.get_mut(&(index, sub))?;
        if !obj.text && data.len() != obj.data.len() {
            return Some(0x0607_0010);
        }
        obj.data = data;
        wrote.push((index, sub));
        None
    }
}

/// Frames as (COB-ID, data).
pub type Frames = Vec<(u32, Vec<u8>)>;

pub struct Bus {
    pub nodes: Vec<Node>,
    /// The master's frames, as slcan lines.
    pub heard: Vec<String>,
    /// SDO requests, as (node, index, sub).
    pub uploads: Vec<(u8, u16, u8)>,
    /// Frames to put on the bus at the next tick.
    pub queued: Frames,
    pub echo: bool,
    ms: u64,
}

impl Bus {
    pub fn standard() -> Bus {
        let mut io = Node::new(5);
        io.identity(0x000F_0191, "SIM-IO 8", 0x401, 12345, 200);
        io.tpdo(
            0,
            0x4000_0185,
            255,
            &[(0x6000, 1, 8), (0x6401, 1, 16), (0x6401, 2, 16)],
            100,
        );
        io.tpdo(1, 0xC000_0285, 255, &[], 0);
        io.put(0x6000, 0, vec![1], false);
        io.put(0x6000, 1, vec![0], false);
        io.put(0x6200, 0, vec![1], false);
        io.put(0x6200, 1, vec![0], true);
        io.put(0x6401, 0, vec![2], false);
        io.put(0x6401, 1, 215i16.to_le_bytes().to_vec(), false);
        io.put(0x6401, 2, (-40i16).to_le_bytes().to_vec(), false);
        io.put(0x6411, 0, vec![1], false);
        io.put(0x6411, 1, vec![0, 0], true);
        io.put(0x2000, 0, vec![0; 4], false);
        io.put(0x2001, 0, 24.1f32.to_le_bytes().to_vec(), false);
        io.put_text(0x2002, "Plant room", true);
        io.state = 0x05;
        let mut drive = Node::new(6);
        drive.identity(0x0002_0192, "SIM-DRIVE", 0x402, 777, 0);
        drive.tpdo(0, 0x4000_0186, 1, &[(0x6041, 0, 16), (0x6064, 0, 32)], 0);
        for n in 1..4 {
            drive.tpdo(n, 0xC000_0286 + 0x100 * u32::from(n), 255, &[], 0);
        }
        drive.put(0x6040, 0, vec![0, 0], true);
        drive.put(0x6041, 0, 0x0250u16.to_le_bytes().to_vec(), false);
        drive.put(0x6064, 0, vec![0; 4], false);
        drive.put(0x606C, 0, vec![0; 4], false);
        drive.put(0x60FF, 0, vec![0; 4], true);
        drive.waits = true;
        Bus {
            nodes: vec![io, drive],
            heard: Vec::new(),
            uploads: Vec::new(),
            queued: Vec::new(),
            echo: false,
            ms: 0,
        }
    }

    pub fn node(&mut self, id: u8) -> &mut Node {
        self.nodes
            .iter_mut()
            .find(|n| n.id == id)
            .expect("a node of the sim")
    }

    /// A frame from the master, and what the nodes answer.
    pub fn frame(&mut self, id: u32, data: &[u8]) -> Frames {
        let mut out = Frames::new();
        if id == 0 && data.len() >= 2 {
            for node in self
                .nodes
                .iter_mut()
                .filter(|n| data[1] == 0 || data[1] == n.id)
            {
                if node.gone {
                    continue;
                }
                match data[0] {
                    0x01 => node.state = 0x05,
                    0x02 => node.state = 0x04,
                    0x80 => node.state = 0x7F,
                    0x81 | 0x82 => {
                        if data[0] == 0x81 {
                            node.set(0x6200, 1, 0);
                            node.set(0x6000, 1, 0);
                        }
                        node.state = if node.waits { 0x7F } else { 0x05 };
                        out.push((0x700 + u32::from(node.id), vec![0]));
                    }
                    _ => {}
                }
            }
            return out;
        }
        if id == 0x080 && data.is_empty() {
            for node in self.nodes.iter().filter(|n| n.state == 0x05 && !n.gone) {
                for (n, tpdo) in node.tpdos.iter().enumerate() {
                    if tpdo.on_sync {
                        out.extend(node.tpdo_frame(n as u16));
                    }
                }
            }
            return out;
        }
        if (0x601..=0x67F).contains(&id) {
            let target = (id - 0x600) as u8;
            if data.len() >= 4 && data[0] >> 5 == 2 {
                self.uploads
                    .push((target, u16::from_le_bytes([data[1], data[2]]), data[3]));
            }
            let Some(node) = self.nodes.iter_mut().find(|n| n.id == target) else {
                return out;
            };
            if node.gone || node.state == 0x04 {
                return out;
            }
            let mut wrote = Vec::new();
            if let Some(answer) = node.sdo(data, &mut wrote) {
                out.push((0x580 + u32::from(target), answer));
            }
            for (index, sub) in wrote {
                out.extend(self.wrote(target, index, sub));
            }
        }
        out
    }

    /// What a node does when an object of it is written.
    fn wrote(&mut self, id: u8, index: u16, sub: u8) -> Frames {
        let node = self.node(id);
        let mut out = Frames::new();
        match (index, sub) {
            (0x6200, 1) => {
                let v = node.get(0x6200, 1);
                node.set(0x6000, 1, v);
            }
            (0x6411, 1) => {
                let v = node.get(0x6411, 1);
                let (code, register) = if v > 1000 {
                    (0x2310u16, 0x03u8)
                } else {
                    (0, 0)
                };
                node.set(0x1001, 0, i64::from(register));
                let mut data = code.to_le_bytes().to_vec();
                data.extend([register, 1, 0, 0, 0, 0]);
                out.push((0x080 + u32::from(id), data));
            }
            (0x6040, 0) => {
                let cw = node.get(0x6040, 0);
                let sw = match cw {
                    c if c & 0x80 != 0 => 0x0250,
                    c if c & 0x0F == 0x0F => 0x0237,
                    c if c & 0x07 == 0x07 => 0x0233,
                    c if c & 0x06 == 0x06 => 0x0231,
                    _ => 0x0250,
                };
                node.set(0x6041, 0, sw);
            }
            _ => {}
        }
        out
    }

    /// `ms` more of time: heartbeats, timed PDOs, and what the nodes do.
    pub fn tick(&mut self, ms: u64) -> Frames {
        let before = self.ms / 1000;
        self.ms += ms;
        let second = self.ms / 1000 != before;
        let mut out = std::mem::take(&mut self.queued);
        for node in &mut self.nodes {
            if node.gone {
                continue;
            }
            if second {
                let up = node.get(0x2000, 0);
                node.set(0x2000, 0, up + 1);
                if node.dict.contains_key(&(0x6401, 1)) {
                    node.set(0x6401, 1, 215 + (self.ms / 1000 % 5) as i64);
                }
            }
            if node.get(0x6041, 0) == 0x0237 {
                let v = node.get(0x60FF, 0);
                node.set(0x606C, 0, v);
                let p = node.get(0x6064, 0);
                node.set(0x6064, 0, p + v * ms as i64 / 1000);
            } else if node.dict.contains_key(&(0x606C, 0)) {
                node.set(0x606C, 0, 0);
            }
            let beat = node.get(0x1017, 0) as u64;
            node.since_beat += ms;
            if beat > 0 && node.since_beat >= beat {
                node.since_beat = 0;
                out.push((0x700 + u32::from(node.id), vec![node.state]));
            }
            for n in 0..node.tpdos.len() {
                let tpdo = &mut node.tpdos[n];
                if tpdo.on_sync || tpdo.every_ms == 0 {
                    continue;
                }
                tpdo.since += ms;
                if tpdo.since >= tpdo.every_ms {
                    tpdo.since = 0;
                    if node.state == 0x05 {
                        out.extend(node.tpdo_frame(n as u16));
                    }
                }
            }
        }
        out
    }
}

/// A frame as an slcan line.
pub fn line(id: u32, data: &[u8]) -> String {
    let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
    format!("t{id:03X}{:X}{hex}\r", data.len())
}

/// A standard frame from an slcan line.
fn parse(text: &str) -> Option<(u32, Vec<u8>)> {
    let rest = text.strip_prefix('t')?;
    let id = u32::from_str_radix(rest.get(..3)?, 16).ok()?;
    let len = usize::from_str_radix(rest.get(3..4)?, 16).ok()?;
    let data = (0..len)
        .map(|i| u8::from_str_radix(rest.get(4 + 2 * i..6 + 2 * i)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    Some((id, data))
}

/// Be the adapter on `listener`, one master at a time.
pub async fn serve(listener: TcpListener, bus: Arc<Mutex<Bus>>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read);
        let mut line_in = Vec::new();
        let mut open = false;
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        loop {
            let out: String = tokio::select! {
                n = lines.read_until(b'\r', &mut line_in) => {
                    if n.unwrap_or(0) == 0 {
                        break;
                    }
                    let text = String::from_utf8_lossy(&line_in).trim().to_string();
                    line_in.clear();
                    match text.chars().next() {
                        None => continue,
                        Some('O' | 'L') => { open = true; "\r".into() }
                        Some('C') => { open = false; "\r".into() }
                        Some('t' | 'T' | 'r' | 'R') if !open => "\x07".into(),
                        Some('t') => {
                            let mut bus = bus.lock().unwrap();
                            if bus.echo {
                                println!("master {text}");
                            }
                            bus.heard.push(text.clone());
                            let mut out = String::from("z\r");
                            if let Some((id, data)) = parse(&text) {
                                for (id, data) in bus.frame(id, &data) {
                                    out.push_str(&line(id, &data));
                                }
                            }
                            out
                        }
                        Some(_) => "\r".into(),
                    }
                }
                _ = tick.tick(), if open => {
                    let frames = bus.lock().unwrap().tick(10);
                    frames.iter().map(|(id, data)| line(*id, data)).collect()
                }
            };
            if !out.is_empty() && write.write_all(out.as_bytes()).await.is_err() {
                break;
            }
        }
    }
}

/// A bus served on a free port: its address and the bus.
pub async fn start() -> (String, Arc<Mutex<Bus>>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let bus = Arc::new(Mutex::new(Bus::standard()));
    let task = tokio::spawn(serve(listener, Arc::clone(&bus)));
    (addr, bus, task)
}
