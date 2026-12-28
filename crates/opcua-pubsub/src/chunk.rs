//! Chunks (Part 14, 7.2.4.4.4): a data set message or a discovery message
//! too large for one network message goes in pieces, each in a network
//! message of its own. [`NetworkMessage::split`] makes them and a
//! [`Reassembler`] puts them back together.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use crate::binary::{Reader, Writer};
use crate::dataset::DataSetMessage;
use crate::discovery::{DiscoveryRequest, DiscoveryResponse};
use crate::error::{Error, Result};
use crate::message::{Body, NetworkMessage, PublisherId};

/// What a chunk is a piece of, from the network message's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Chunked {
    DataSet,
    DiscoveryRequest,
    DiscoveryResponse,
}

impl Chunked {
    pub(crate) fn of(kind: u8) -> Result<Chunked> {
        match kind {
            0 => Ok(Chunked::DataSet),
            1 => Ok(Chunked::DiscoveryRequest),
            2 => Ok(Chunked::DiscoveryResponse),
            other => Err(Error::unsupported(format!(
                "a chunk of a network message of type {other}"
            ))),
        }
    }

    pub(crate) fn kind(self) -> u8 {
        match self {
            Chunked::DataSet => 0,
            Chunked::DiscoveryRequest => 1,
            Chunked::DiscoveryResponse => 2,
        }
    }
}

/// A piece of a message (Table 159).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub of: Chunked,
    /// The data set writer's id, from the payload header (Table 158);
    /// discovery messages have none.
    pub writer_id: Option<u16>,
    /// The sequence number of the message this is a piece of.
    pub sequence: u16,
    /// Where the piece goes in the whole message, in bytes.
    pub offset: u32,
    /// The whole message's size in bytes.
    pub total_size: u32,
    pub data: Vec<u8>,
}

impl Chunk {
    pub(crate) fn read(r: &mut Reader, of: Chunked, writer_id: Option<u16>) -> Result<Chunk> {
        let sequence = r.u16()?;
        let offset = r.u32()?;
        let total_size = r.u32()?;
        let data = r.byte_string("the chunk data")?.unwrap_or_default();
        Ok(Chunk {
            of,
            writer_id,
            sequence,
            offset,
            total_size,
            data,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        w.u16(self.sequence);
        w.u32(self.offset);
        w.u32(self.total_size);
        w.byte_string(&self.data)
    }
}

impl NetworkMessage {
    /// The message as network messages of at most `most` bytes each:
    /// itself when it fits, and otherwise each of its data set messages (or
    /// its discovery message) in chunks, with this message's header. The
    /// group header's sequence number and network message number go up by
    /// one for each chunk after the first.
    pub fn split(&self, most: usize) -> Result<Vec<NetworkMessage>> {
        if self.encode()?.len() <= most {
            return Ok(vec![self.clone()]);
        }
        let fallback = self.group.and_then(|g| g.sequence_number).unwrap_or(0);
        let mut wholes = Vec::new();
        match &self.body {
            Body::DataSets(messages) => {
                for m in messages {
                    let mut w = Writer::new();
                    m.write(&mut w)?;
                    let writer_id = self.payload_header.then_some(m.writer_id).flatten();
                    wholes.push((
                        Chunked::DataSet,
                        writer_id,
                        m.sequence.unwrap_or(fallback),
                        w.out,
                    ));
                }
            }
            Body::DiscoveryRequest(request) => {
                let mut w = Writer::new();
                request.write(&mut w)?;
                wholes.push((Chunked::DiscoveryRequest, None, fallback, w.out));
            }
            Body::DiscoveryResponse(response) => {
                let mut w = Writer::new();
                response.write(&mut w)?;
                wholes.push((Chunked::DiscoveryResponse, None, response.sequence(), w.out));
            }
            Body::Chunk(_) | Body::Secured => {
                return Err(Error::encode(
                    "a chunk or a secured message is not split again",
                ))
            }
        }
        let mut out = Vec::new();
        for (of, writer_id, sequence, bytes) in wholes {
            let total_size = u32::try_from(bytes.len())
                .map_err(|_| Error::encode("a message over 4 GiB cannot be chunked"))?;
            let mut chunk = self.clone();
            chunk.payload_header = writer_id.is_some();
            chunk.body = Body::Chunk(Chunk {
                of,
                writer_id,
                sequence,
                offset: 0,
                total_size,
                data: Vec::new(),
            });
            let room = most.saturating_sub(chunk.encode()?.len());
            if room == 0 {
                return Err(Error::encode(format!(
                    "{most} bytes leave no room for a chunk's data"
                )));
            }
            for (i, piece) in bytes.chunks(room).enumerate() {
                let mut c = chunk.clone();
                if let Body::Chunk(body) = &mut c.body {
                    body.offset = (i * room) as u32;
                    body.data = piece.to_vec();
                }
                out.push(c);
            }
        }
        for (i, m) in out.iter_mut().enumerate() {
            if let Some(g) = &mut m.group {
                let step = i as u16;
                g.sequence_number = g.sequence_number.map(|n| n.wrapping_add(step));
                g.network_message_number = g.network_message_number.map(|n| n.wrapping_add(step));
            }
        }
        Ok(out)
    }
}

/// Bounds on what a [`Reassembler`] holds for messages not yet whole. A
/// chunk can come from anyone on the network, so these keep a stranger
/// from making it hold more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The largest whole message, in bytes.
    pub largest: usize,
    /// The most messages being put together at once; past it, the oldest
    /// is dropped.
    pub pending: usize,
    /// The most bytes held for them all, counting each piece as 64 bytes
    /// more than it is; past it, the oldest are dropped.
    pub bytes: usize,
    /// The most pieces one message may come in.
    pub pieces: usize,
    /// How long a message waits for its missing pieces.
    pub wait: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            largest: 8 << 20,
            pending: 1024,
            bytes: 64 << 20,
            pieces: 16384,
            wait: Duration::from_secs(5),
        }
    }
}

/// What a piece costs to hold, on top of its bytes.
const PIECE_COST: usize = 64;

type Key = (Option<PublisherId>, Option<u16>, Chunked, Option<u16>, u16);

struct Pending {
    total: u32,
    pieces: BTreeMap<u32, Vec<u8>>,
    got: usize,
    cost: usize,
    since: Instant,
    order: u64,
}

/// Puts chunked messages back together. Pieces are matched by publisher,
/// writer group, writer and sequence number; they may come in any order,
/// and a piece heard twice (as on two networks) counts once.
///
/// ```
/// use opcua_pubsub::{DataSetMessage, NetworkMessage, PublisherId, Reassembler, Variant};
/// use std::time::Instant;
///
/// let set = DataSetMessage::key_frame(1, vec![Variant::String("x".repeat(3000))]);
/// let message = NetworkMessage::data(PublisherId::UInt16(7), 100, vec![set]);
/// let datagrams = message.split(1472)?;
/// assert_eq!(datagrams.len(), 3);
///
/// let mut reassembler = Reassembler::default();
/// let mut whole = None;
/// for d in datagrams.iter().rev() {
///     // As a socket gives them.
///     let heard = NetworkMessage::decode(&d.encode()?)?;
///     whole = reassembler.add(heard, Instant::now())?;
/// }
/// assert_eq!(whole, Some(message));
/// # Ok::<(), opcua_pubsub::Error>(())
/// ```
#[derive(Default)]
pub struct Reassembler {
    limits: Limits,
    pending: HashMap<Key, Pending>,
    held: usize,
    next: u64,
}

impl Reassembler {
    /// A reassembler within these limits; [`Limits::default`] gives the
    /// limits the OPC Foundation's .NET stack uses.
    pub fn new(limits: Limits) -> Reassembler {
        Reassembler {
            limits,
            ..Reassembler::default()
        }
    }

    /// The messages waiting for pieces.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Take a network message. One that is not a chunk comes back as it
    /// is. A chunk that completes its message gives that message, with
    /// this chunk's header; any other gives None. A piece that cannot be
    /// part of its message (past its end, over one already held, of a
    /// different size, or too large) is refused and the rest kept.
    pub fn add(&mut self, message: NetworkMessage, now: Instant) -> Result<Option<NetworkMessage>> {
        let Body::Chunk(chunk) = &message.body else {
            return Ok(Some(message));
        };
        self.expire(now);
        let total = chunk.total_size as usize;
        let end = u64::from(chunk.offset) + chunk.data.len() as u64;
        if total == 0 || chunk.data.is_empty() {
            return Err(Error::invalid("a chunk with no data"));
        }
        if total > self.limits.largest {
            return Err(Error::invalid(format!(
                "a chunked message of {total} bytes, over the {} allowed",
                self.limits.largest
            )));
        }
        if end > u64::from(chunk.total_size) {
            return Err(Error::invalid(format!(
                "a chunk ends at {end}, past its message's {total} bytes"
            )));
        }
        if chunk.offset == 0 && chunk.data.len() == total {
            return whole(&message, &chunk.data).map(Some);
        }
        let key = (
            message.publisher_id.clone(),
            message.writer_group_id(),
            chunk.of,
            chunk.writer_id,
            chunk.sequence,
        );
        if let Some(p) = self.pending.get(&key) {
            if p.total != chunk.total_size {
                return Err(Error::invalid(format!(
                    "a chunk says its message has {total} bytes, another said {}",
                    p.total
                )));
            }
            if let Some((&at, held)) = p.pieces.range(chunk.offset..).next() {
                if at == chunk.offset && *held == chunk.data {
                    return Ok(None);
                }
                if u64::from(at) < end {
                    return Err(Error::invalid("a chunk over another of its message"));
                }
            }
            if let Some((&at, held)) = p.pieces.range(..chunk.offset).next_back() {
                if u64::from(at) + held.len() as u64 > u64::from(chunk.offset) {
                    return Err(Error::invalid("a chunk over another of its message"));
                }
            }
            if p.pieces.len() >= self.limits.pieces {
                return Err(Error::invalid(format!(
                    "a message in more than {} chunks",
                    self.limits.pieces
                )));
            }
        }
        let cost = chunk.data.len() + PIECE_COST;
        self.make_room(&key, cost);
        let order = self.next;
        self.next += 1;
        let p = self.pending.entry(key.clone()).or_insert(Pending {
            total: chunk.total_size,
            pieces: BTreeMap::new(),
            got: 0,
            cost: 0,
            since: now,
            order,
        });
        p.pieces.insert(chunk.offset, chunk.data.clone());
        p.got += chunk.data.len();
        p.cost += cost;
        self.held += cost;
        if p.got < total {
            return Ok(None);
        }
        let p = self.pending.remove(&key).expect("just held");
        self.held -= p.cost;
        // No piece overlaps another and every one ends within the total,
        // so pieces adding up to it cover it.
        let mut bytes = Vec::with_capacity(total);
        for piece in p.pieces.into_values() {
            bytes.extend(piece);
        }
        whole(&message, &bytes).map(Some)
    }

    /// Drop the messages that have waited longer than the limit; how many.
    pub fn expire(&mut self, now: Instant) -> usize {
        let wait = self.limits.wait;
        let before = self.pending.len();
        let mut freed = 0;
        self.pending.retain(|_, p| {
            let keep = now.saturating_duration_since(p.since) < wait;
            if !keep {
                freed += p.cost;
            }
            keep
        });
        self.held -= freed;
        before - self.pending.len()
    }

    /// Drop the oldest messages until one more piece fits.
    fn make_room(&mut self, key: &Key, cost: usize) {
        loop {
            let new = !self.pending.contains_key(key);
            let full = (new && self.pending.len() >= self.limits.pending)
                || self.held + cost > self.limits.bytes;
            if !full || self.pending.is_empty() {
                return;
            }
            let oldest = self
                .pending
                .iter()
                .min_by_key(|(_, p)| p.order)
                .map(|(k, _)| k.clone())
                .expect("not empty");
            let p = self.pending.remove(&oldest).expect("just found");
            self.held -= p.cost;
        }
    }
}

/// The message a chunk's whole bytes make, with the chunk's header.
fn whole(chunk: &NetworkMessage, bytes: &[u8]) -> Result<NetworkMessage> {
    let Body::Chunk(c) = &chunk.body else {
        unreachable!("only chunks are put together")
    };
    let mut r = Reader::new(bytes);
    let body = match c.of {
        Chunked::DataSet => Body::DataSets(vec![DataSetMessage::read(&mut r, c.writer_id)?]),
        Chunked::DiscoveryRequest => Body::DiscoveryRequest(DiscoveryRequest::read(&mut r)?),
        Chunked::DiscoveryResponse => Body::DiscoveryResponse(DiscoveryResponse::read(&mut r)?),
    };
    Ok(NetworkMessage {
        publisher_id: chunk.publisher_id.clone(),
        dataset_class_id: chunk.dataset_class_id,
        group: chunk.group,
        payload_header: c.writer_id.is_some(),
        timestamp: chunk.timestamp,
        picoseconds: chunk.picoseconds,
        promoted_fields: chunk.promoted_fields.clone(),
        security: None,
        body,
    })
}
