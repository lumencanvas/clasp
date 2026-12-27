//! A small S7 PLC in memory, for tests and simulators.
//!
//! It answers as a CPU with PUT/GET permitted does: inputs, outputs,
//! flags, data blocks, timers and counters, read and written in items,
//! with each item refused on its own when its block does not exist or it
//! runs past the end. It can also play a CPU at one rack and slot, or one
//! with PUT/GET not permitted.
//!
//! ```no_run
//! # async fn run() -> std::io::Result<()> {
//! use s7comm::server::{Memory, Server};
//! let memory = Memory::new();
//! memory.add_db(1, 64);
//! let server = Server::bind("127.0.0.1:1102", memory.clone()).await?;
//! tokio::spawn(server.run());
//! # Ok(())
//! # }
//! ```

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream, ToSocketAddrs};

use crate::area::Area;
use crate::error::{Error, ItemError};
use crate::frame::{self, Cotp};
use crate::pdu::{self, Pdu, Spec};

/// The PLC's memory, shared by its connections and by whoever holds a
/// clone, to set inputs or look at what was written.
#[derive(Clone)]
pub struct Memory(Arc<Mutex<Areas>>);

struct Areas {
    inputs: Vec<u8>,
    outputs: Vec<u8>,
    flags: Vec<u8>,
    timers: Vec<u8>,
    counters: Vec<u8>,
    blocks: BTreeMap<u16, Vec<u8>>,
}

impl Default for Memory {
    fn default() -> Memory {
        Memory::new()
    }
}

impl Memory {
    /// 1024 bytes each of inputs and outputs, 8192 of flags, 256 timers,
    /// 256 counters, and no data blocks.
    pub fn new() -> Memory {
        Memory(Arc::new(Mutex::new(Areas {
            inputs: vec![0; 1024],
            outputs: vec![0; 1024],
            flags: vec![0; 8192],
            timers: vec![0; 512],
            counters: vec![0; 512],
            blocks: BTreeMap::new(),
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Areas> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Add data block `number`, `size` bytes of zeros, or make it so.
    pub fn add_db(&self, number: u16, size: usize) {
        self.lock().blocks.insert(number, vec![0; size]);
    }

    /// `len` bytes of `area` from `start` (timers and counters: `len` of
    /// them from number `start`), or why a PLC would refuse the read.
    pub fn read(&self, area: Area, start: u32, len: u32) -> Result<Vec<u8>, ItemError> {
        let mut areas = self.lock();
        let (bytes, from, to) = areas.place(area, start, len, false)?;
        Ok(bytes[from..to].to_vec())
    }

    /// Write `data` at `start`, as [`read`](Self::read) counts.
    pub fn write(&self, area: Area, start: u32, data: &[u8]) -> Result<(), ItemError> {
        let mut areas = self.lock();
        let len = data.len() as u32 / area.unit();
        let (bytes, from, to) = areas.place(area, start, len, true)?;
        if to - from != data.len() {
            return Err(ItemError {
                code: ItemError::SIZE_MISMATCH,
            });
        }
        bytes[from..to].copy_from_slice(data);
        Ok(())
    }

    pub fn read_bit(&self, area: Area, byte: u32, bit: u8) -> Result<bool, ItemError> {
        Ok(self.read(area, byte, 1)?[0] >> bit & 1 == 1)
    }

    pub fn write_bit(&self, area: Area, byte: u32, bit: u8, value: bool) -> Result<(), ItemError> {
        let mut areas = self.lock();
        let (bytes, from, _) = areas.place(area, byte, 1, true)?;
        if value {
            bytes[from] |= 1 << bit;
        } else {
            bytes[from] &= !(1 << bit);
        }
        Ok(())
    }
}

impl Areas {
    /// The bytes of `area`, and where `len` units from `start` are in them.
    fn place(
        &mut self,
        area: Area,
        start: u32,
        len: u32,
        writing: bool,
    ) -> Result<(&mut Vec<u8>, usize, usize), ItemError> {
        let refuse = |code| Err(ItemError { code });
        let bytes = match area {
            Area::Inputs => &mut self.inputs,
            Area::Outputs => &mut self.outputs,
            // A request names the peripheral area alone: a read is of the
            // inputs, a write of the outputs.
            Area::PeripheralInputs | Area::PeripheralOutputs if writing => &mut self.outputs,
            Area::PeripheralInputs | Area::PeripheralOutputs => &mut self.inputs,
            Area::Flags => &mut self.flags,
            Area::Timers => &mut self.timers,
            Area::Counters => &mut self.counters,
            Area::DataBlock(n) => match self.blocks.get_mut(&n) {
                Some(block) => block,
                None => return refuse(ItemError::NO_SUCH_OBJECT),
            },
        };
        let from = start as usize * area.unit() as usize;
        let to = from + len as usize * area.unit() as usize;
        if len == 0 || to > bytes.len() {
            return refuse(ItemError::OUT_OF_RANGE);
        }
        Ok((bytes, from, to))
    }
}

/// How the PLC answers.
struct Config {
    pdu: u16,
    /// The low byte of the TSAP it answers to: its rack and slot.
    cpu: Option<u8>,
    put_get: bool,
}

/// The PLC on a TCP port.
pub struct Server {
    listener: TcpListener,
    memory: Memory,
    config: Config,
}

impl Server {
    pub async fn bind(addr: impl ToSocketAddrs, memory: Memory) -> io::Result<Server> {
        Ok(Server {
            listener: TcpListener::bind(addr).await?,
            memory,
            config: Config {
                pdu: 480,
                cpu: None,
                put_get: true,
            },
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// The most PDU size it agrees to: 480 unless set.
    pub fn pdu_size(mut self, size: u16) -> Server {
        self.config.pdu = size.max(64);
        self
    }

    /// Answer only connections to the CPU in `rack` and `slot`, closing
    /// others as a PLC does; any CPU unless set.
    pub fn rack_slot(mut self, rack: u8, slot: u8) -> Server {
        self.config.cpu = Some((rack & 0x07) << 5 | (slot & 0x1F));
        self
    }

    /// Refuse every read and write as a CPU with PUT/GET not permitted
    /// does.
    pub fn put_get(mut self, permitted: bool) -> Server {
        self.config.put_get = permitted;
        self
    }

    /// Take connections until the listener fails, each in a task of its
    /// own. Dropping the future (or aborting its task) closes them all, as
    /// a PLC switched off would.
    pub async fn run(self) -> io::Result<()> {
        let config = Arc::new(self.config);
        let mut sessions = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = self.listener.accept().await?;
            while sessions.try_join_next().is_some() {}
            let memory = self.memory.clone();
            let config = Arc::clone(&config);
            sessions.spawn(async move {
                let _ = session(stream, memory, config).await;
            });
        }
    }
}

async fn session(mut stream: TcpStream, memory: Memory, config: Arc<Config>) -> Result<(), Error> {
    stream.set_nodelay(true)?;
    let body = frame::read_frame(&mut stream).await?;
    let Cotp::ConnectRequest {
        src_ref,
        calling,
        called,
        tpdu,
    } = frame::parse(&body)?
    else {
        return Ok(());
    };
    if config
        .cpu
        .is_some_and(|cpu| called.map(|t| t as u8) != Some(cpu))
    {
        return Ok(());
    }
    let tpdu_code = tpdu.unwrap_or(frame::TPDU_CODE).min(frame::TPDU_CODE);
    let confirm = frame::connect_confirm(
        src_ref,
        tpdu_code,
        calling.unwrap_or(0),
        called.unwrap_or(0),
    );
    stream.write_all(&confirm).await?;
    let tpdu = frame::tpdu_size(tpdu_code);
    let mut size = config.pdu;
    loop {
        let message = frame::read_message(&mut stream).await?;
        let job = pdu::parse(&message)?;
        if job.rosctr != pdu::JOB {
            return Ok(());
        }
        let refuse = |class, code| pdu::ack_data(job.pdu_ref, (class, code), &[], &[]);
        let answer = match job.params.first().copied() {
            Some(pdu::SETUP) => {
                size = pdu::setup_size(job.params)?.clamp(64, config.pdu);
                pdu::ack_data(job.pdu_ref, (0, 0), &pdu::setup(size), &[])
            }
            _ if message.len() > usize::from(size) => refuse(0x85, 0x00),
            Some(pdu::READ | pdu::WRITE) if !config.put_get => refuse(0x81, 0x04),
            Some(pdu::READ) => read(&memory, &job).unwrap_or_else(|| refuse(0x84, 0x04)),
            Some(pdu::WRITE) => write(&memory, &job).unwrap_or_else(|| refuse(0x84, 0x04)),
            _ => refuse(0x81, 0x04),
        };
        let answer = if answer.len() > usize::from(size) {
            refuse(0x85, 0x00)
        } else {
            answer
        };
        stream.write_all(&frame::data(&answer, tpdu)).await?;
    }
}

fn read(memory: &Memory, job: &Pdu<'_>) -> Option<Vec<u8>> {
    let specs = pdu::take_items(job.params)?;
    let mut data = Vec::new();
    for (i, spec) in specs.iter().enumerate() {
        let last = i + 1 == specs.len();
        match fetch(memory, spec) {
            Ok((transport, bytes)) => {
                pdu::put_data(&mut data, pdu::SUCCESS, transport, &bytes, last)
            }
            Err(refused) => pdu::put_data(&mut data, refused.code, 0, &[], last),
        }
    }
    let params = [pdu::READ, specs.len() as u8];
    Some(pdu::ack_data(job.pdu_ref, (0, 0), &params, &data))
}

/// An item's data transport size and bytes.
fn fetch(memory: &Memory, spec: &Spec) -> Result<(u8, Vec<u8>), ItemError> {
    let count = u32::from(spec.count);
    match (spec.transport, spec.area) {
        (pdu::BIT, _) if spec.area.unit() == 1 && spec.bit < 8 => {
            let on = memory.read_bit(spec.area, spec.start, spec.bit)?;
            Ok((pdu::DATA_BIT, vec![u8::from(on)]))
        }
        (pdu::BYTE, area) if area.unit() == 1 => {
            Ok((pdu::DATA_BYTES, memory.read(area, spec.start, count)?))
        }
        (pdu::TIMER, Area::Timers) | (pdu::COUNTER, Area::Counters) => {
            Ok((pdu::DATA_OCTETS, memory.read(spec.area, spec.start, count)?))
        }
        _ => Err(ItemError {
            code: ItemError::TYPE_NOT_SUPPORTED,
        }),
    }
}

fn write(memory: &Memory, job: &Pdu<'_>) -> Option<Vec<u8>> {
    let specs = pdu::take_items(job.params)?;
    let items = pdu::take_data(job.data, specs.len()).ok()?;
    let codes: Vec<u8> = specs
        .iter()
        .zip(items)
        .map(|(spec, (_, bytes))| {
            let written = match (spec.transport, spec.area) {
                (pdu::BIT, area) if area.unit() == 1 && spec.bit < 8 && bytes.len() == 1 => {
                    memory.write_bit(area, spec.start, spec.bit, bytes[0] & 1 == 1)
                }
                (pdu::BYTE, area) if area.unit() == 1 => {
                    if bytes.len() != usize::from(spec.count) {
                        Err(ItemError {
                            code: ItemError::SIZE_MISMATCH,
                        })
                    } else {
                        memory.write(area, spec.start, &bytes)
                    }
                }
                (pdu::TIMER, Area::Timers) | (pdu::COUNTER, Area::Counters) => {
                    memory.write(spec.area, spec.start, &bytes)
                }
                _ => Err(ItemError {
                    code: ItemError::TYPE_NOT_SUPPORTED,
                }),
            };
            written.map_or_else(|e| e.code, |()| pdu::SUCCESS)
        })
        .collect();
    let params = [pdu::WRITE, specs.len() as u8];
    Some(pdu::ack_data(job.pdu_ref, (0, 0), &params, &codes))
}
