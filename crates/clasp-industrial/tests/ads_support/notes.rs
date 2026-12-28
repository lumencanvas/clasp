//! Device notifications in the PLC in memory: added one at a time or with
//! a sum command, sent when their bytes change, and gone with their
//! connection, as TwinCAT keeps them.

use std::collections::{BTreeMap, HashMap};

/// Who asked: the connection, and the AMS addresses of the client and of
/// the runtime asked.
#[derive(Clone, Copy)]
pub struct Caller {
    pub conn: usize,
    pub client: [u8; 8],
    pub plc: [u8; 8],
}

struct Note {
    caller: Caller,
    group: u32,
    offset: u32,
    length: usize,
    cycle: u32,
    /// The bytes last sent.
    sent: Option<Vec<u8>>,
}

#[derive(Default)]
pub struct Notes {
    by_handle: HashMap<u32, Note>,
}

/// A handle and its bytes.
type Sampled = (u32, Vec<u8>);

fn word(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .unwrap_or(0)
}

/// ADSERR_DEVICE_NOTIFYHNDINVALID
const NO_SUCH: u32 = 0x714;

impl Notes {
    /// Add one from its request (group, offset, length, mode, delay, cycle):
    /// its handle.
    /// The lowest free number, as a PLC gives freed ones again.
    pub fn add(&mut self, caller: Caller, request: &[u8]) -> u32 {
        let mut handle = 0x2001;
        while self.by_handle.contains_key(&handle) {
            handle += 1;
        }
        self.by_handle.insert(
            handle,
            Note {
                caller,
                group: word(request, 0),
                offset: word(request, 4),
                length: word(request, 8) as usize,
                cycle: word(request, 20),
                sent: None,
            },
        );
        handle
    }

    /// Delete one of the caller's: its result.
    pub fn delete(&mut self, caller: Caller, handle: u32) -> u32 {
        match self.by_handle.get(&handle) {
            Some(note) if note.caller.conn == caller.conn => {
                self.by_handle.remove(&handle);
                0
            }
            _ => NO_SUCH,
        }
    }

    /// A sum add of `count` requests of 40 bytes: each result and handle.
    pub fn add_many(&mut self, caller: Caller, count: usize, written: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for i in 0..count {
            let handle = self.add(caller, written.get(40 * i..40 * i + 40).unwrap_or_default());
            out.extend(0u32.to_le_bytes());
            out.extend(handle.to_le_bytes());
        }
        out
    }

    /// A sum delete of `count` handles: each result.
    pub fn delete_many(&mut self, caller: Caller, count: usize, written: &[u8]) -> Vec<u8> {
        (0..count)
            .flat_map(|i| self.delete(caller, word(written, 4 * i)).to_le_bytes())
            .collect()
    }

    /// A connection closed: its notifications go with it.
    pub fn close(&mut self, conn: usize) {
        self.by_handle.retain(|_, n| n.caller.conn != conn);
    }

    pub fn len(&self) -> usize {
        self.by_handle.len()
    }

    /// How often each is looked at, as asked, in 100 ns.
    pub fn cycles(&self) -> Vec<u32> {
        self.by_handle.values().map(|n| n.cycle).collect()
    }

    /// The packets to send on `conn` for the notifications whose bytes, by
    /// `read`, changed since last sent: one per client and runtime.
    pub fn due(
        &mut self,
        conn: usize,
        read: impl Fn(u32, u32, usize) -> Result<Vec<u8>, u32>,
    ) -> Vec<Vec<u8>> {
        let mut by: BTreeMap<([u8; 8], [u8; 8]), Vec<Sampled>> = BTreeMap::new();
        for (&handle, note) in self.by_handle.iter_mut() {
            if note.caller.conn != conn {
                continue;
            }
            // A handle of a program gone sends nothing.
            let Ok(now) = read(note.group, note.offset, note.length) else {
                continue;
            };
            if note.sent.as_ref() != Some(&now) {
                note.sent = Some(now.clone());
                by.entry((note.caller.client, note.caller.plc))
                    .or_default()
                    .push((handle, now));
            }
        }
        by.into_iter()
            .map(|((client, plc), samples)| packet(client, plc, &samples))
            .collect()
    }
}

/// A DeviceNotification to the client at `to` from the runtime at `from`:
/// one stamp with every sample.
fn packet(to: [u8; 8], from: [u8; 8], samples: &[Sampled]) -> Vec<u8> {
    let mut stamp = Vec::new();
    // 2026 as a FILETIME, near enough.
    stamp.extend(134_100_000_000_000_000u64.to_le_bytes());
    stamp.extend((samples.len() as u32).to_le_bytes());
    for (handle, data) in samples {
        stamp.extend(handle.to_le_bytes());
        stamp.extend((data.len() as u32).to_le_bytes());
        stamp.extend(data);
    }
    let mut data = Vec::new();
    // The length of what follows it.
    data.extend((4 + stamp.len() as u32).to_le_bytes());
    data.extend(1u32.to_le_bytes());
    data.extend(stamp);
    let mut out = vec![0, 0];
    out.extend((32 + data.len() as u32).to_le_bytes());
    out.extend(to);
    out.extend(from);
    out.extend(8u16.to_le_bytes()); // DeviceNotification
    out.extend(4u16.to_le_bytes()); // a request, over TCP
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(data);
    out
}
