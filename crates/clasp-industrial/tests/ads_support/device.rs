//! A TwinCAT PLC in memory, for the ADS tests and `examples/ads_sim.rs`:
//! an AMS router on TCP that answers ADS requests for a small program's
//! symbols, as TwinCAT does. Like TwinCAT it takes one connection from a
//! computer, closing the older when a newer comes, closes one from a NetId
//! it has no route for, and gives a port to a client that asks for one,
//! as the router on a PLC's own computer does. It sends device
//! notifications when their bytes change, looking every 20 ms.

#![allow(dead_code)]

#[path = "notes.rs"]
mod notes;

use notes::{Caller, Notes};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// The index group of the PLC's memory here.
pub const MEMORY: u32 = 0x4040;

/// ADS base types.
pub const REAL32: u32 = 4;
pub const INT16: u32 = 2;
pub const INT32: u32 = 3;
pub const BIT: u32 = 33;
pub const STRING: u32 = 30;
pub const WSTRING: u32 = 31;
pub const BIGTYPE: u32 = 65;

/// A symbol of the program.
#[derive(Clone, Debug)]
pub struct Sym {
    pub name: String,
    pub offset: u32,
    pub size: u32,
    pub base: u32,
    pub ty: String,
    /// In the symbol upload, as a variable of a program or list; members
    /// and elements are found by name only.
    pub listed: bool,
}

fn sym(name: &str, offset: u32, size: u32, base: u32, ty: &str, listed: bool) -> Sym {
    Sym {
        name: name.into(),
        offset,
        size,
        base,
        ty: ty.into(),
        listed,
    }
}

struct State {
    memory: Vec<u8>,
    symbols: Vec<Sym>,
    version: u8,
    /// Sum commands are served.
    sum: bool,
    /// The connection from each computer, to be closed by a newer, and
    /// how many requests it has served.
    live: HashMap<IpAddr, (Arc<Notify>, Arc<AtomicUsize>)>,
    /// Handles given out: each symbol's name and the version it was given
    /// at.
    handles: HashMap<u32, (String, u8)>,
    next_handle: u32,
    /// Connections closed by a newer one from the same computer after
    /// they had served more than one request.
    kicked: usize,
    connections: usize,
    notes: Notes,
    /// Answering nothing, as a PLC busy for a moment.
    hang: bool,
}

/// The PLC. Dropping it stops it.
pub struct Plc {
    pub addr: SocketAddr,
    pub net_id: [u8; 6],
    pub port: u16,
    routes: Option<Vec<[u8; 6]>>,
    state: Arc<Mutex<State>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Plc {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The program: what each symbol is and holds.
fn program() -> (Vec<Sym>, Vec<u8>) {
    let symbols = vec![
        sym("MAIN.fTemp", 0, 4, REAL32, "REAL", true),
        sym("MAIN.bRun", 4, 1, BIT, "BOOL", true),
        sym("MAIN.nCount", 8, 4, INT32, "DINT", true),
        sym("MAIN.sName", 12, 21, STRING, "STRING(20)", true),
        sym("MAIN.aSpeeds", 34, 8, INT16, "ARRAY [0..3] OF INT", true),
        sym("MAIN.aSpeeds[2]", 38, 2, INT16, "INT", false),
        sym("MAIN.stMotor", 44, 8, BIGTYPE, "ST_Motor", true),
        sym("MAIN.stMotor.fAmps", 44, 4, REAL32, "REAL", false),
        sym("MAIN.stMotor.bOn", 48, 1, BIT, "BOOL", false),
        sym("GVL.nSetpoint", 60, 2, INT16, "INT", true),
        sym("GVL.wsLabel", 64, 22, WSTRING, "WSTRING(10)", true),
    ];
    let mut memory = vec![0u8; 1024];
    memory[0..4].copy_from_slice(&21.5f32.to_le_bytes());
    memory[4] = 1;
    memory[8..12].copy_from_slice(&7i32.to_le_bytes());
    memory[12..18].copy_from_slice(b"Line 1");
    for (i, n) in [1i16, 2, 3, 4].iter().enumerate() {
        memory[34 + 2 * i..36 + 2 * i].copy_from_slice(&n.to_le_bytes());
    }
    memory[44..48].copy_from_slice(&3.25f32.to_le_bytes());
    memory[48] = 1;
    memory[60..62].copy_from_slice(&500i16.to_le_bytes());
    for (i, u) in "Ventil".encode_utf16().enumerate() {
        memory[64 + 2 * i..66 + 2 * i].copy_from_slice(&u.to_le_bytes());
    }
    (symbols, memory)
}

impl Plc {
    /// A PLC with NetId `net_id` on `addr` (such as `127.0.0.1:0`), its
    /// runtime on AMS port 851, with routes for `routes` (every NetId when
    /// None).
    pub async fn start(addr: &str, net_id: [u8; 6], routes: Option<Vec<[u8; 6]>>) -> Plc {
        let listener = TcpListener::bind(addr).await.unwrap();
        let (symbols, memory) = program();
        let state = Arc::new(Mutex::new(State {
            memory,
            symbols,
            version: 1,
            sum: true,
            live: HashMap::new(),
            handles: HashMap::new(),
            next_handle: 0x1000,
            kicked: 0,
            connections: 0,
            notes: Notes::default(),
            hang: false,
        }));
        let plc = Plc {
            addr: listener.local_addr().unwrap(),
            net_id,
            port: 851,
            routes,
            state,
            task: Mutex::new(None),
        };
        plc.accept(listener);
        plc
    }

    fn accept(&self, listener: TcpListener) {
        let (state, routes, net_id) = (self.state.clone(), self.routes.clone(), self.net_id);
        let task = tokio::spawn(async move {
            while let Ok((socket, peer)) = listener.accept().await {
                let state = state.clone();
                let routes = routes.clone();
                tokio::spawn(serve(socket, peer, net_id, 851, routes, state));
            }
        });
        *self.task.lock().unwrap() = Some(task);
    }

    /// Switched off: no connections, none taken.
    pub fn stop(&self) {
        if let Some(task) = self.task.lock().unwrap().take() {
            task.abort();
        }
        for (close, _) in self.state().live.drain().map(|(_, live)| live) {
            close.notify_one();
        }
    }

    /// Switched on again, on the same address.
    pub async fn resume(&self) {
        let listener = TcpListener::bind(self.addr).await.unwrap();
        self.accept(listener);
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn find(&self, name: &str) -> Sym {
        self.state()
            .symbols
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
            .cloned()
            .unwrap_or_else(|| panic!("no symbol {name}"))
    }

    /// The bytes `name` holds.
    pub fn get(&self, name: &str) -> Vec<u8> {
        let s = self.find(name);
        self.state().memory[s.offset as usize..(s.offset + s.size) as usize].to_vec()
    }

    /// The bytes at `offset` of the PLC's memory, whatever is there.
    pub fn raw(&self, offset: usize, n: usize) -> Vec<u8> {
        self.state().memory[offset..offset + n].to_vec()
    }

    /// Put `bytes` in `name`, as the program would.
    pub fn set(&self, name: &str, bytes: &[u8]) {
        let s = self.find(name);
        let at = s.offset as usize;
        self.state().memory[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// A download: every symbol moves `by` bytes, and the version with it.
    pub fn change_program(&self, by: u32) {
        let mut state = self.state();
        let old = state.memory.clone();
        state.memory = vec![0u8; old.len()];
        let n = old.len() - by as usize;
        state.memory[by as usize..].copy_from_slice(&old[..n]);
        for s in &mut state.symbols {
            s.offset += by;
        }
        state.version = state.version.wrapping_add(1);
    }

    /// Handles given out and not yet released.
    pub fn handles(&self) -> usize {
        self.state().handles.len()
    }

    pub fn hang(&self, on: bool) {
        self.state().hang = on;
    }

    pub fn serve_sums(&self, on: bool) {
        self.state().sum = on;
    }

    /// Connections closed by a newer one from the same computer while in
    /// use, and connections made.
    pub fn kicked(&self) -> usize {
        self.state().kicked
    }

    pub fn connections(&self) -> usize {
        self.state().connections
    }

    /// Device notifications added and not deleted.
    pub fn notifications(&self) -> usize {
        self.state().notes.len()
    }

    /// How often each notification is looked at, as asked, in 100 ns.
    pub fn cycles(&self) -> Vec<u32> {
        self.state().notes.cycles()
    }
}

/// A connection's end: its notifications go, and stop being sent.
struct Gone {
    state: Arc<Mutex<State>>,
    conn: usize,
    sender: JoinHandle<()>,
}

impl Drop for Gone {
    fn drop(&mut self) {
        self.sender.abort();
        self.state.lock().unwrap().notes.close(self.conn);
    }
}

/// Send `conn`'s notifications whose bytes changed, every 20 ms.
async fn send_notes(
    state: Arc<Mutex<State>>,
    conn: usize,
    writer: Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
) {
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    loop {
        tick.tick().await;
        let packets = {
            let mut s = state.lock().unwrap();
            let mut notes = std::mem::take(&mut s.notes);
            let packets = notes.due(conn, |g, o, n| s.read(g, o, n));
            s.notes = notes;
            packets
        };
        for packet in packets {
            if writer.lock().await.write_all(&packet).await.is_err() {
                return;
            }
        }
    }
}

async fn serve(
    socket: TcpStream,
    peer: SocketAddr,
    net_id: [u8; 6],
    port: u16,
    routes: Option<Vec<[u8; 6]>>,
    state: Arc<Mutex<State>>,
) {
    let close = Arc::new(Notify::new());
    let served = Arc::new(AtomicUsize::new(0));
    let conn = {
        let mut s = state.lock().unwrap();
        s.connections += 1;
        if let Some((older, had)) = s.live.insert(peer.ip(), (close.clone(), served.clone())) {
            // A connection in use, not a probe, taken over.
            if had.load(Ordering::SeqCst) > 1 {
                s.kicked += 1;
            }
            older.notify_one();
        }
        s.connections
    };
    let (mut socket, writer) = socket.into_split();
    let writer = Arc::new(tokio::sync::Mutex::new(writer));
    let _gone = Gone {
        state: state.clone(),
        conn,
        sender: tokio::spawn(send_notes(state.clone(), conn, writer.clone())),
    };
    loop {
        let mut head = [0u8; 6];
        let read = tokio::select! {
            r = socket.read_exact(&mut head) => r,
            _ = close.notified() => return,
        };
        if read.is_err() {
            break;
        }
        let length = u32::from_le_bytes([head[2], head[3], head[4], head[5]]) as usize;
        if head[..2] == [0, 0x10] || head[..2] == [1, 0] {
            // A port asked of the router here, or given back.
            let mut port = [0u8; 2];
            if length != 2 || socket.read_exact(&mut port).await.is_err() {
                break;
            }
            if head[0] == 0 {
                let mut reply = vec![0, 0x10, 8, 0, 0, 0];
                reply.extend(net_id);
                reply.extend(32905u16.to_le_bytes());
                if writer.lock().await.write_all(&reply).await.is_err() {
                    break;
                }
            }
            continue;
        }
        if head[..2] != [0, 0] || !(32..=1 << 20).contains(&length) {
            break;
        }
        let mut ams = vec![0u8; length];
        if socket.read_exact(&mut ams).await.is_err() {
            break;
        }
        let source: [u8; 6] = ams[8..14].try_into().unwrap();
        // A client of the router here has the PLC's own NetId.
        if source != net_id && routes.as_ref().is_some_and(|r| !r.contains(&source)) {
            // No route: TwinCAT drops the connection.
            break;
        }
        if state.lock().unwrap().hang {
            continue;
        }
        served.fetch_add(1, Ordering::SeqCst);
        let target: [u8; 6] = ams[0..6].try_into().unwrap();
        let target_port = u16::from_le_bytes([ams[6], ams[7]]);
        let command = u16::from_le_bytes([ams[16], ams[17]]);
        let data = &ams[32..];
        let (error, reply) = if target != net_id {
            (0x7, Vec::new())
        } else if target_port != port {
            (0x6, Vec::new())
        } else {
            let caller = Caller {
                conn,
                client: ams[8..16].try_into().unwrap(),
                plc: ams[0..8].try_into().unwrap(),
            };
            (0, answer(&state, caller, command, data))
        };
        let mut out = Vec::with_capacity(38 + reply.len());
        out.extend([0, 0]);
        out.extend((32 + reply.len() as u32).to_le_bytes());
        out.extend(&ams[8..16]); // to the source
        out.extend(&ams[0..8]); // from the target
        out.extend(command.to_le_bytes());
        out.extend(5u16.to_le_bytes()); // a response
        out.extend((reply.len() as u32).to_le_bytes());
        out.extend((error as u32).to_le_bytes());
        out.extend(&ams[28..32]); // invoke id
        out.extend(&reply);
        if writer.lock().await.write_all(&out).await.is_err() {
            break;
        }
    }
    let mut s = state.lock().unwrap();
    if s.live
        .get(&peer.ip())
        .is_some_and(|(c, _)| Arc::ptr_eq(c, &close))
    {
        s.live.remove(&peer.ip());
    }
}

fn word(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}

/// The reply data to an ADS command: its result first.
fn answer(state: &Mutex<State>, caller: Caller, command: u16, data: &[u8]) -> Vec<u8> {
    let mut state = state.lock().unwrap();
    let with = |result: u32, body: &[u8]| {
        let mut out = result.to_le_bytes().to_vec();
        out.extend(body);
        out
    };
    let with_length = |result: Result<Vec<u8>, u32>| match result {
        Ok(bytes) => {
            let mut out = 0u32.to_le_bytes().to_vec();
            out.extend((bytes.len() as u32).to_le_bytes());
            out.extend(bytes);
            out
        }
        Err(code) => {
            let mut out = code.to_le_bytes().to_vec();
            out.extend(0u32.to_le_bytes());
            out
        }
    };
    match command {
        // ReadDeviceInfo
        1 => {
            let mut name = [0u8; 16];
            name[..9].copy_from_slice(b"Plc30 App");
            let mut body = vec![3, 1];
            body.extend(4026u16.to_le_bytes());
            body.extend(name);
            with(0, &body)
        }
        // Read
        2 => with_length(state.read(word(data, 0), word(data, 4), word(data, 8) as usize)),
        // Write
        3 => {
            let n = word(data, 8) as usize;
            let bytes = data.get(12..12 + n).unwrap_or_default().to_vec();
            with(
                state
                    .write(word(data, 0), word(data, 4), &bytes)
                    .err()
                    .unwrap_or(0),
                &[],
            )
        }
        // ReadState: run.
        4 => with(0, &[5, 0, 0, 0]),
        // AddDeviceNotification
        6 => {
            let handle = state.notes.add(caller, data);
            with(0, &handle.to_le_bytes())
        }
        // DeleteDeviceNotification
        7 => with(state.notes.delete(caller, word(data, 0)), &[]),
        // ReadWrite
        9 => {
            let (group, offset, length) = (word(data, 0), word(data, 4), word(data, 8) as usize);
            let n = word(data, 12) as usize;
            let written = data.get(16..16 + n).unwrap_or_default().to_vec();
            match group {
                // Notifications added and deleted with sum commands.
                0xF085 if state.sum => {
                    with_length(Ok(state.notes.add_many(caller, offset as usize, &written)))
                }
                0xF086 if state.sum => with_length(Ok(state.notes.delete_many(
                    caller,
                    offset as usize,
                    &written,
                ))),
                _ => with_length(state.read_write(group, offset, length, &written)),
            }
        }
        _ => with(0x701, &[]),
    }
}

impl State {
    fn read(&self, group: u32, offset: u32, length: usize) -> Result<Vec<u8>, u32> {
        match group {
            MEMORY => self
                .memory
                .get(offset as usize..offset as usize + length)
                .map(<[u8]>::to_vec)
                .ok_or(0x703),
            0xF008 => Ok(vec![self.version]),
            // A value by handle, while the handle is of this program.
            0xF005 => {
                let (name, version) = self.handles.get(&offset).cloned().ok_or(0x710u32)?;
                if version != self.version {
                    return Err(0x711);
                }
                let s = self
                    .symbols
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(&name))
                    .ok_or(0x710u32)?;
                self.read(MEMORY, s.offset, length.min(s.size as usize))
            }
            0xF00F => {
                let (symbols, types) = (self.upload(), self.types());
                let mut info = [0u8; 64];
                let count = self.symbols.iter().filter(|s| s.listed).count() as u32;
                info[0..4].copy_from_slice(&count.to_le_bytes());
                info[4..8].copy_from_slice(&(symbols.len() as u32).to_le_bytes());
                info[8..12].copy_from_slice(&2u32.to_le_bytes());
                info[12..16].copy_from_slice(&(types.len() as u32).to_le_bytes());
                Ok(info[..length.min(64)].to_vec())
            }
            0xF00B => Some(self.upload())
                .filter(|u| u.len() <= length)
                .ok_or(0x705),
            0xF00E => Some(self.types())
                .filter(|t| t.len() <= length)
                .ok_or(0x705),
            _ => Err(0x702),
        }
    }

    fn write(&mut self, group: u32, offset: u32, bytes: &[u8]) -> Result<(), u32> {
        match group {
            MEMORY => {
                let at = offset as usize;
                let place = self.memory.get_mut(at..at + bytes.len()).ok_or(0x703u32)?;
                place.copy_from_slice(bytes);
                Ok(())
            }
            // A value by handle: where its symbol is now, while the handle
            // is of this program.
            0xF005 => {
                let (name, version) = self.handles.get(&offset).cloned().ok_or(0x710u32)?;
                if version != self.version {
                    return Err(0x711);
                }
                let s = self
                    .symbols
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(&name))
                    .cloned()
                    .ok_or(0x710u32)?;
                if bytes.len() != s.size as usize {
                    return Err(0x705);
                }
                self.write(MEMORY, s.offset, bytes)
            }
            0xF006 => {
                let handle = word(bytes, 0);
                self.handles.remove(&handle).map(|_| ()).ok_or(0x710)
            }
            0xF008 | 0xF00B | 0xF00E | 0xF00F => Err(0x704),
            _ => Err(0x702),
        }
    }

    fn named(&self, written: &[u8]) -> Option<&Sym> {
        let name = String::from_utf8_lossy(written);
        let name = name.trim_end_matches('\0');
        self.symbols
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    fn read_write(
        &mut self,
        group: u32,
        offset: u32,
        length: usize,
        written: &[u8],
    ) -> Result<Vec<u8>, u32> {
        match group {
            // Where a symbol is, its size and type.
            0xF009 => {
                let s = self.named(written).ok_or(0x710u32)?;
                let e = entry(s);
                if e.len() > length {
                    return Err(0x705);
                }
                Ok(e)
            }
            0xF003 => {
                let name = self.named(written).ok_or(0x710u32)?.name.clone();
                let handle = self.next_handle;
                self.next_handle += 1;
                self.handles.insert(handle, (name, self.version));
                Ok(handle.to_le_bytes().to_vec())
            }
            0xF007 => {
                let s = self.named(written).ok_or(0x710u32)?;
                let mut out = MEMORY.to_le_bytes().to_vec();
                out.extend(s.offset.to_le_bytes());
                out.extend(s.size.to_le_bytes());
                Ok(out)
            }
            // Sum read, each result with its length, then the data.
            0xF083 | 0xF080 if self.sum => {
                let count = offset as usize;
                let mut heads = Vec::new();
                let mut body = Vec::new();
                for i in 0..count {
                    let (g, o, n) = (
                        word(written, 12 * i),
                        word(written, 12 * i + 4),
                        word(written, 12 * i + 8) as usize,
                    );
                    let (code, mut bytes) = match self.read(g, o, n) {
                        Ok(bytes) => (0, bytes),
                        Err(code) => (code, Vec::new()),
                    };
                    heads.extend(code.to_le_bytes());
                    if group == 0xF083 {
                        heads.extend((bytes.len() as u32).to_le_bytes());
                    }
                    bytes.resize(n, 0);
                    body.extend(bytes);
                }
                heads.extend(body);
                Ok(heads)
            }
            // Sum write and read: each result and the length it has, then
            // the data as long as each is.
            0xF082 if self.sum => {
                let count = offset as usize;
                let mut at = 16 * count;
                let mut heads = Vec::new();
                let mut body = Vec::new();
                for i in 0..count {
                    let (g, o, r, w) = (
                        word(written, 16 * i),
                        word(written, 16 * i + 4),
                        word(written, 16 * i + 8) as usize,
                        word(written, 16 * i + 12) as usize,
                    );
                    let input = written.get(at..at + w).unwrap_or_default().to_vec();
                    at += w;
                    match self.read_write(g, o, r, &input) {
                        Ok(bytes) => {
                            heads.extend(0u32.to_le_bytes());
                            heads.extend((bytes.len() as u32).to_le_bytes());
                            body.extend(bytes);
                        }
                        Err(code) => {
                            heads.extend(code.to_le_bytes());
                            heads.extend(0u32.to_le_bytes());
                        }
                    }
                }
                heads.extend(body);
                Ok(heads)
            }
            // Sum write: each result.
            0xF081 if self.sum => {
                let count = offset as usize;
                let mut at = 12 * count;
                let mut out = Vec::new();
                for i in 0..count {
                    let (g, o, n) = (
                        word(written, 12 * i),
                        word(written, 12 * i + 4),
                        word(written, 12 * i + 8) as usize,
                    );
                    let bytes = written.get(at..at + n).unwrap_or_default().to_vec();
                    at += n;
                    out.extend(self.write(g, o, &bytes).err().unwrap_or(0).to_le_bytes());
                }
                Ok(out)
            }
            0xF080..=0xF086 => Err(0x701),
            _ => Err(0x702),
        }
    }

    /// The symbol upload: each listed symbol's entry.
    fn upload(&self) -> Vec<u8> {
        self.symbols
            .iter()
            .filter(|s| s.listed)
            .flat_map(entry)
            .collect()
    }

    /// The data type upload: ST_Motor and the array of INT.
    fn types(&self) -> Vec<u8> {
        let mut out = type_entry(
            "ST_Motor",
            8,
            BIGTYPE,
            &[],
            &[("fAmps", "REAL", 0, 4, REAL32), ("bOn", "BOOL", 4, 1, BIT)],
        );
        out.extend(type_entry("ARRAY [0..3] OF INT", 8, INT16, &[(0, 4)], &[]));
        out
    }
}

/// An AdsSymbolEntry.
fn entry(s: &Sym) -> Vec<u8> {
    let mut e = Vec::new();
    e.extend(0u32.to_le_bytes());
    for n in [MEMORY, s.offset, s.size, s.base] {
        e.extend(n.to_le_bytes());
    }
    e.extend(0u16.to_le_bytes()); // flags
    e.extend(0u16.to_le_bytes()); // array dimensions, of old
    for n in [s.name.len(), s.ty.len(), 0] {
        e.extend((n as u16).to_le_bytes());
    }
    for text in [s.name.as_str(), s.ty.as_str(), ""] {
        e.extend(text.as_bytes());
        e.push(0);
    }
    let n = e.len() as u32;
    e[..4].copy_from_slice(&n.to_le_bytes());
    e
}

/// An AdsDatatypeEntry, with its fields as entries of their own.
fn type_entry(
    name: &str,
    size: u32,
    base: u32,
    array: &[(i32, i32)],
    fields: &[(&str, &str, u32, u32, u32)],
) -> Vec<u8> {
    fn one(
        name: &str,
        ty: &str,
        size: u32,
        offset: u32,
        base: u32,
        array: &[(i32, i32)],
        subs: u16,
    ) -> Vec<u8> {
        let mut e = Vec::new();
        e.extend(0u32.to_le_bytes()); // its size, below
        e.extend(1u32.to_le_bytes()); // version
        e.extend(0u16.to_le_bytes());
        e.extend(0u16.to_le_bytes());
        e.extend(0u32.to_le_bytes());
        for n in [size, offset, base, 0] {
            e.extend(n.to_le_bytes());
        }
        for n in [
            name.len() as u16,
            ty.len() as u16,
            0,
            array.len() as u16,
            subs,
        ] {
            e.extend(n.to_le_bytes());
        }
        for text in [name, ty, ""] {
            e.extend(text.as_bytes());
            e.push(0);
        }
        for (lower, count) in array {
            e.extend(lower.to_le_bytes());
            e.extend(count.to_le_bytes());
        }
        e
    }
    let mut e = one(name, "", size, 0, base, array, fields.len() as u16);
    for (field, ty, offset, size, base) in fields {
        let mut f = one(field, ty, *size, *offset, *base, &[], 0);
        let n = f.len() as u32;
        f[..4].copy_from_slice(&n.to_le_bytes());
        e.extend(f);
    }
    let n = e.len() as u32;
    e[..4].copy_from_slice(&n.to_le_bytes());
    e
}
