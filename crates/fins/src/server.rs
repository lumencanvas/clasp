//! A small Omron PLC in memory, to test against: it answers memory area
//! reads and writes and controller data read, over FINS/UDP and FINS/TCP
//! on the same port, as an Ethernet port does.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::JoinHandle;

use crate::area::Area;
use crate::client::{MAX_READ, MAX_WRITE};
use crate::frame::{self, Frame};

/// Words in each area, the most a FINS address reaches.
const WORDS: usize = 0x1_0000;
/// Its node number unless told another.
pub const NODE: u8 = 1;

struct Memory {
    /// By word code, for each area the server keeps.
    words: Vec<(u8, Vec<u16>)>,
    /// Timer and counter completion flags, by FINS address.
    flags: Vec<bool>,
    model: String,
    version: String,
    node: u8,
    /// The next node number FINS/TCP gives a client that asks for any.
    next_client: u8,
}

impl Memory {
    fn area(&mut self, code: u8) -> &mut Vec<u16> {
        let at = match self.words.iter().position(|(c, _)| *c == code) {
            Some(at) => at,
            None => {
                self.words.push((code, vec![0; WORDS]));
                self.words.len() - 1
            }
        };
        &mut self.words[at].1
    }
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
    /// Serve at `addr` (port 0 for any) as FINS node [`NODE`]: a UDP
    /// command to another node goes unanswered, as on a real port.
    pub async fn bind(addr: &str) -> std::io::Result<Server> {
        let tcp = TcpListener::bind(addr).await?;
        let addr = tcp.local_addr()?;
        let udp = UdpSocket::bind(addr).await?;
        let memory = Arc::new(Mutex::new(Memory {
            words: Vec::new(),
            flags: vec![false; WORDS],
            model: "CJ2M-CPU31".into(),
            version: "02.00".into(),
            node: NODE,
            next_client: 2,
        }));
        let tasks = Arc::new(Mutex::new(Vec::new()));
        let m = memory.clone();
        let t = tasks.clone();
        let tcp_task = tokio::spawn(async move {
            while let Ok((stream, _)) = tcp.accept().await {
                let task = tokio::spawn(serve_tcp(stream, m.clone()));
                let mut t = t.lock().unwrap();
                t.retain(|task: &JoinHandle<()>| !task.is_finished());
                t.push(task);
            }
        });
        let m = memory.clone();
        let udp_task = tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            while let Ok((n, peer)) = udp.recv_from(&mut buf).await {
                if let Some(back) = answer(&buf[..n], &m) {
                    let _ = udp.send_to(&back, peer).await;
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

    /// Answer as node `node` instead.
    pub fn set_node(&self, node: u8) {
        self.memory.lock().unwrap().node = node;
    }

    /// The model and version it gives.
    pub fn set_model(&self, model: &str, version: &str) {
        let mut m = self.memory.lock().unwrap();
        m.model = model.to_string();
        m.version = version.to_string();
    }

    pub fn set_words(&self, area: Area, word: u32, words: &[u16]) {
        let mut m = self.memory.lock().unwrap();
        let at = (area.base() + word) as usize;
        m.area(area.word_code())[at..at + words.len()].copy_from_slice(words);
    }

    pub fn words(&self, area: Area, word: u32, count: u32) -> Vec<u16> {
        let mut m = self.memory.lock().unwrap();
        let at = (area.base() + word) as usize;
        m.area(area.word_code())[at..at + count as usize].to_vec()
    }

    /// Set bits from bit `bit` of `word`, or for timers and counters their
    /// completion flags from number `word`.
    pub fn set_bits(&self, area: Area, word: u32, bit: u8, bits: &[bool]) {
        let mut m = self.memory.lock().unwrap();
        let start = Start::of(area, word, bit);
        for (i, on) in bits.iter().enumerate() {
            start.set(&mut m, i as u32, *on);
        }
    }

    pub fn bits(&self, area: Area, word: u32, bit: u8, count: u32) -> Vec<bool> {
        let mut m = self.memory.lock().unwrap();
        let start = Start::of(area, word, bit);
        (0..count).map(|i| start.get(&mut m, i)).collect()
    }
}

/// Where a bit read or write starts.
struct Start {
    /// The word code of the area its bits are in, or none for flags.
    words: Option<u8>,
    at: u32,
}

impl Start {
    fn of(area: Area, word: u32, bit: u8) -> Start {
        if area.flags() {
            Start {
                words: None,
                at: area.base() + word,
            }
        } else {
            Start {
                words: Some(area.word_code()),
                at: word * 16 + u32::from(bit),
            }
        }
    }

    fn from_code(code: u8, word: u32, bit: u8) -> Option<Start> {
        let (area, number) = Area::from_bit_code(code, word)?;
        Some(Start::of(area, number, bit))
    }

    fn last(&self, count: u32) -> u32 {
        match self.words {
            None => self.at + count - 1,
            Some(_) => (self.at + count - 1) / 16,
        }
    }

    fn get(&self, m: &mut Memory, i: u32) -> bool {
        let at = self.at + i;
        match self.words {
            None => m.flags[at as usize],
            Some(code) => m.area(code)[(at / 16) as usize] & (1 << (at % 16)) != 0,
        }
    }

    fn set(&self, m: &mut Memory, i: u32, on: bool) {
        let at = self.at + i;
        match self.words {
            None => m.flags[at as usize] = on,
            Some(code) => {
                let word = &mut m.area(code)[(at / 16) as usize];
                let mask = 1u16 << (at % 16);
                *word = if on { *word | mask } else { *word & !mask };
            }
        }
    }
}

async fn serve_tcp(mut stream: TcpStream, memory: Arc<Mutex<Memory>>) {
    let mut client = 0u8;
    loop {
        let mut head = [0u8; frame::TCP_HEADER_LEN];
        if stream.read_exact(&mut head).await.is_err() {
            return;
        }
        let Ok((len, command, _)) = frame::tcp_header(&head) else {
            let _ = stream.write_all(&frame::tcp_with_error(3, 0x01, &[])).await;
            return;
        };
        let mut payload = vec![0u8; len];
        if stream.read_exact(&mut payload).await.is_err() {
            return;
        }
        let back = match command {
            frame::TCP_NODE_REQUEST => {
                let mut m = memory.lock().unwrap();
                let asked = payload.get(3).copied().unwrap_or(0);
                client = if asked == 0 {
                    let given = m.next_client;
                    m.next_client = m.next_client.wrapping_add(1).max(2);
                    given
                } else {
                    asked
                };
                let mut nodes = u32::from(client).to_be_bytes().to_vec();
                nodes.extend_from_slice(&u32::from(m.node).to_be_bytes());
                frame::tcp(frame::TCP_NODE_ANSWER, &nodes)
            }
            frame::TCP_FRAME if client != 0 => match answer(&payload, &memory) {
                Some(back) => frame::tcp(frame::TCP_FRAME, &back),
                None => continue,
            },
            // A frame before the node numbers are settled, or a command
            // FINS/TCP does not have.
            _ => frame::tcp_with_error(3, 0x03, &[]),
        };
        if stream.write_all(&back).await.is_err() {
            return;
        }
    }
}

/// The answer to one command, or none when it is not for this node.
fn answer(bytes: &[u8], memory: &Mutex<Memory>) -> Option<Vec<u8>> {
    let asked = frame::parse(bytes).ok()?;
    let mut m = memory.lock().unwrap();
    if asked.answer || asked.to.node != m.node {
        return None;
    }
    Some(match handle(&asked, &mut m) {
        Ok(data) => frame::answer(&asked, 0, &data),
        Err(end) => frame::answer(&asked, end, &[]),
    })
}

fn handle(asked: &Frame, m: &mut Memory) -> Result<Vec<u8>, u16> {
    match asked.command {
        frame::MEMORY_READ | frame::MEMORY_WRITE => memory_command(asked, m),
        frame::CONTROLLER_READ => {
            let mut out = Vec::with_capacity(80);
            for (text, len) in [(&m.model, 20), (&m.version, 20), (&String::new(), 40)] {
                let mut field = text.as_bytes().to_vec();
                field.resize(len, b' ');
                out.extend_from_slice(&field);
            }
            Ok(out)
        }
        _ => Err(0x0401),
    }
}

fn memory_command(asked: &Frame, m: &mut Memory) -> Result<Vec<u8>, u16> {
    let d = &asked.data;
    if d.len() < 6 {
        return Err(0x1002);
    }
    let code = d[0];
    let word = u32::from(u16::from_be_bytes([d[1], d[2]]));
    let bit = d[3];
    let count = u32::from(u16::from_be_bytes([d[4], d[5]]));
    let data = &d[6..];
    let write = asked.command == frame::MEMORY_WRITE;
    let most = if write { MAX_WRITE } else { MAX_READ };
    if count == 0 || count > most {
        return Err(0x110B);
    }
    if let Some((area, number)) = Area::from_word_code(code, word) {
        if bit != 0 {
            return Err(0x1103);
        }
        if number + count - 1 > area.last() {
            return Err(0x1104);
        }
        let words = m.area(code);
        let at = word as usize;
        if !write {
            return Ok(words[at..at + count as usize]
                .iter()
                .flat_map(|w| w.to_be_bytes())
                .collect());
        }
        if !area.writable(number) {
            return Err(0x2101);
        }
        if data.len() != count as usize * 2 {
            return Err(0x1003);
        }
        for (i, pair) in data.as_chunks::<2>().0.iter().enumerate() {
            words[at + i] = u16::from_be_bytes(*pair);
        }
        return Ok(Vec::new());
    }
    let (area, number) = Area::from_bit_code(code, word).ok_or(0x1101u16)?;
    if bit > 15 || (area.flags() && bit != 0) {
        return Err(0x1103);
    }
    let start = Start::from_code(code, word, bit).ok_or(0x1101u16)?;
    let last_word = if area.flags() {
        number + count - 1
    } else {
        start.last(count) - area.base()
    };
    if last_word > area.last() {
        return Err(0x1104);
    }
    if !write {
        return Ok((0..count).map(|i| u8::from(start.get(m, i))).collect());
    }
    if area.flags() || !area.writable(number) {
        return Err(0x2101);
    }
    if data.len() != count as usize || data.iter().any(|b| *b > 1) {
        return Err(0x1003);
    }
    for (i, on) in data.iter().enumerate() {
        start.set(m, i as u32, *on == 1);
    }
    Ok(Vec::new())
}
