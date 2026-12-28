//! J1939's transport protocol, by listening: a message longer than a
//! frame comes as a connection message (TP.CM) saying its group, size and
//! packet count, then numbered packets of seven bytes (TP.DT), either to
//! every node (BAM) or to one after a request to send (RTS and CTS). The
//! gateway puts each back together, by sender and receiver.

use std::collections::HashMap;
use tokio::time::{Duration, Instant};

use super::{pgn, Id, TP_CM, TP_DT};

/// How long a transfer may go without a packet before it is dropped
/// (J1939's T1 is 750 ms; a little more is allowed).
const QUIET: Duration = Duration::from_millis(1250);
/// The longest message the transport protocol carries.
pub const LONGEST: usize = 1785;

const RTS: u8 = 16;
const BAM: u8 = 32;
const ABORT: u8 = 255;

/// A message put back together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Whole {
    pub pgn: u32,
    pub sa: u8,
    pub data: Vec<u8>,
}

struct Transfer {
    pgn: u32,
    size: usize,
    packets: Vec<Option<[u8; 7]>>,
    got: usize,
    touched: Instant,
}

#[derive(Default)]
pub struct Assembler {
    transfers: HashMap<(u8, u8), Transfer>,
}

impl Assembler {
    /// Takes a TP.CM or TP.DT frame; gives the message it completes.
    pub fn take(&mut self, id: Id, data: &[u8], now: Instant) -> Option<Whole> {
        self.transfers
            .retain(|_, t| now.duration_since(t.touched) < QUIET);
        match id.pgn {
            TP_CM => {
                self.control(id, data, now);
                None
            }
            TP_DT => self.packet(id, data, now),
            _ => None,
        }
    }

    pub fn clear(&mut self) {
        self.transfers.clear();
    }

    fn control(&mut self, id: Id, data: &[u8], now: Instant) {
        let key = (id.sa, id.da);
        match data.first().copied() {
            Some(BAM | RTS) if data.len() >= 8 => {
                let size = usize::from(u16::from_le_bytes([data[1], data[2]]));
                let count = usize::from(data[3]);
                let group = pgn(u32::from(data[5])
                    | (u32::from(data[6]) << 8)
                    | (u32::from(data[7]) << 16));
                if size == 0 || size > LONGEST || count < size.div_ceil(7) {
                    self.transfers.remove(&key);
                    return;
                }
                self.transfers.insert(
                    key,
                    Transfer {
                        pgn: group,
                        size,
                        packets: vec![None; count],
                        got: 0,
                        touched: now,
                    },
                );
            }
            // Either end may give up.
            Some(ABORT) => {
                self.transfers.remove(&key);
                self.transfers.remove(&(id.da, id.sa));
            }
            _ => {}
        }
    }

    fn packet(&mut self, id: Id, data: &[u8], now: Instant) -> Option<Whole> {
        let key = (id.sa, id.da);
        let transfer = self.transfers.get_mut(&key)?;
        let seq = usize::from(*data.first()?);
        if seq == 0 || seq > transfer.packets.len() {
            return None;
        }
        let mut packet = [0xFF; 7];
        for (to, from) in packet.iter_mut().zip(&data[1..]) {
            *to = *from;
        }
        // A packet sent again replaces the first.
        if transfer.packets[seq - 1].replace(packet).is_none() {
            transfer.got += 1;
        }
        transfer.touched = now;
        if transfer.got < transfer.packets.len() {
            return None;
        }
        let transfer = self.transfers.remove(&key)?;
        let mut data: Vec<u8> = transfer.packets.into_iter().flatten().flatten().collect();
        data.truncate(transfer.size);
        Some(Whole {
            pgn: transfer.pgn,
            sa: id.sa,
            data,
        })
    }
}
