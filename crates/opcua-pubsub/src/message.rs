//! The UADP NetworkMessage (Part 14, 7.2.4.4): what one datagram, or one
//! MQTT message, carries. Its header says who published it and how it is
//! laid out; its payload is data set messages or discovery.

use std::fmt;

use crate::binary::{Reader, Writer};
use crate::chunk::{Chunk, Chunked};
use crate::dataset::DataSetMessage;
use crate::discovery::{DiscoveryRequest, DiscoveryResponse};
use crate::error::{Error, Result};
use crate::time::DateTime;
use crate::types::Guid;
use crate::variant::Variant;

/// The most data set messages one network message can name in its
/// payload header (the count is a byte).
pub const MOST_MESSAGES: usize = 255;

/// Who published a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PublisherId {
    Byte(u8),
    UInt16(u16),
    UInt32(u32),
    UInt64(u64),
    String(String),
}

impl fmt::Display for PublisherId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PublisherId::Byte(v) => write!(f, "{v}"),
            PublisherId::UInt16(v) => write!(f, "{v}"),
            PublisherId::UInt32(v) => write!(f, "{v}"),
            PublisherId::UInt64(v) => write!(f, "{v}"),
            PublisherId::String(v) => f.write_str(v),
        }
    }
}

/// The writer group a message came from, and where it is in its run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct GroupHeader {
    pub writer_group_id: Option<u16>,
    pub group_version: Option<u32>,
    pub network_message_number: Option<u16>,
    pub sequence_number: Option<u16>,
}

/// The security header of a signed or encrypted message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SecurityHeader {
    pub signed: bool,
    pub encrypted: bool,
    pub force_key_reset: bool,
    pub token_id: u32,
    pub nonce: Vec<u8>,
    pub footer_size: Option<u16>,
}

/// What a network message carries.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    DataSets(Vec<DataSetMessage>),
    DiscoveryRequest(DiscoveryRequest),
    DiscoveryResponse(DiscoveryResponse),
    /// A piece of a message too large for one network message; a
    /// [`Reassembler`](crate::Reassembler) puts the pieces together.
    Chunk(Chunk),
    /// Signed or encrypted: the payload needs keys from a security key
    /// service, which this crate does not have.
    Secured,
}

/// A network message.
#[derive(Debug, Clone, PartialEq)]
pub struct NetworkMessage {
    pub publisher_id: Option<PublisherId>,
    pub dataset_class_id: Option<Guid>,
    pub group: Option<GroupHeader>,
    /// Whether the data set writer ids were sent before the payload (for
    /// a chunk, whether it has a writer id).
    pub payload_header: bool,
    pub timestamp: Option<DateTime>,
    pub picoseconds: Option<u16>,
    pub promoted_fields: Vec<Variant>,
    pub security: Option<SecurityHeader>,
    pub body: Body,
}

impl NetworkMessage {
    /// A network message of data set messages from a publisher and one of
    /// its writer groups, with the writer ids in a payload header.
    pub fn data(
        publisher_id: PublisherId,
        writer_group_id: u16,
        messages: Vec<DataSetMessage>,
    ) -> NetworkMessage {
        NetworkMessage {
            publisher_id: Some(publisher_id),
            dataset_class_id: None,
            group: Some(GroupHeader {
                writer_group_id: Some(writer_group_id),
                ..GroupHeader::default()
            }),
            payload_header: true,
            timestamp: None,
            picoseconds: None,
            promoted_fields: Vec::new(),
            security: None,
            body: Body::DataSets(messages),
        }
    }

    /// The writer group's id, when the message says it.
    pub fn writer_group_id(&self) -> Option<u16> {
        self.group.and_then(|g| g.writer_group_id)
    }

    /// Read a network message. A secured one reads as far as its header,
    /// with [`Body::Secured`]; a chunk reads as [`Body::Chunk`].
    pub fn decode(bytes: &[u8]) -> Result<NetworkMessage> {
        let mut r = Reader::new(bytes);
        let flags = r.u8("the UADP flags")?;
        let version = flags & 0x0F;
        if version != 1 {
            return Err(Error::unsupported(format!(
                "UADP version {version}; only version 1 is defined"
            )));
        }
        let ext1 = if flags & 0x80 != 0 {
            r.u8("the extended flags")?
        } else {
            0
        };
        let ext2 = if ext1 & 0x80 != 0 {
            r.u8("the extended flags")?
        } else {
            0
        };
        let publisher_id = if flags & 0x10 != 0 {
            Some(match ext1 & 0x07 {
                0 => PublisherId::Byte(r.u8("a PublisherId")?),
                1 => PublisherId::UInt16(r.u16()?),
                2 => PublisherId::UInt32(r.u32()?),
                3 => PublisherId::UInt64(r.u64()?),
                4 => PublisherId::String(r.string("a PublisherId")?),
                other => return Err(Error::invalid(format!("a PublisherId of the type {other}"))),
            })
        } else {
            None
        };
        let dataset_class_id = (ext1 & 0x08 != 0).then(|| Guid::read(&mut r)).transpose()?;
        let kind = (ext2 >> 2) & 0x07;
        let chunk = ext2 & 0x01 != 0;
        let group = if flags & 0x20 != 0 {
            let g = r.u8("the group header")?;
            Some(GroupHeader {
                writer_group_id: (g & 0x01 != 0).then(|| r.u16()).transpose()?,
                group_version: (g & 0x02 != 0).then(|| r.u32()).transpose()?,
                network_message_number: (g & 0x04 != 0).then(|| r.u16()).transpose()?,
                sequence_number: (g & 0x08 != 0).then(|| r.u16()).transpose()?,
            })
        } else {
            None
        };
        // Discovery has no payload header; a chunk's is its writer id.
        let payload_header = flags & 0x40 != 0 && kind == 0;
        let chunk_writer = if payload_header && chunk {
            Some(r.u16()?)
        } else {
            None
        };
        let writer_ids = if payload_header && !chunk {
            let n = usize::from(r.u8("the payload header")?);
            if n == 0 {
                return Err(Error::invalid("a payload header names no data set message"));
            }
            let mut ids = Vec::with_capacity(n);
            for _ in 0..n {
                ids.push(r.u16()?);
            }
            ids
        } else {
            Vec::new()
        };
        let timestamp = (ext1 & 0x20 != 0)
            .then(|| r.i64())
            .transpose()?
            .map(DateTime);
        let picoseconds = (ext1 & 0x40 != 0).then(|| r.u16()).transpose()?;
        let promoted_fields = if ext2 & 0x02 != 0 {
            let size = usize::from(r.u16()?);
            let mut part = r.part(size, "the promoted fields")?;
            let mut fields = Vec::new();
            while !part.is_empty() {
                fields.push(Variant::read(&mut part, 0)?);
            }
            fields
        } else {
            Vec::new()
        };
        let security = if ext1 & 0x10 != 0 {
            Some(read_security(&mut r)?)
        } else {
            None
        };
        let body = if security.is_some() {
            Body::Secured
        } else if chunk {
            Body::Chunk(Chunk::read(&mut r, Chunked::of(kind)?, chunk_writer)?)
        } else {
            match kind {
                0 => Body::DataSets(read_payload(&mut r, &writer_ids)?),
                1 => Body::DiscoveryRequest(DiscoveryRequest::read(&mut r)?),
                2 => Body::DiscoveryResponse(DiscoveryResponse::read(&mut r)?),
                other => {
                    return Err(Error::unsupported(format!(
                        "a network message of type {other}"
                    )))
                }
            }
        };
        Ok(NetworkMessage {
            publisher_id,
            dataset_class_id,
            group,
            payload_header,
            timestamp,
            picoseconds,
            promoted_fields,
            security,
            body,
        })
    }

    /// Write the message. Secured messages cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let kind = match &self.body {
            Body::DataSets(_) => 0u8,
            Body::DiscoveryRequest(_) => 1,
            Body::DiscoveryResponse(_) => 2,
            Body::Chunk(c) => {
                if c.writer_id.is_some() && c.of != Chunked::DataSet {
                    return Err(Error::encode(
                        "a chunk of a discovery message has no writer id",
                    ));
                }
                c.of.kind()
            }
            Body::Secured => {
                return Err(Error::encode(
                    "secured messages are not written by this crate",
                ))
            }
        };
        let chunk = match &self.body {
            Body::Chunk(c) => Some(c),
            _ => None,
        };
        let ext2 =
            u8::from(chunk.is_some()) | u8::from(!self.promoted_fields.is_empty()) << 1 | kind << 2;
        let id_type = match &self.publisher_id {
            None | Some(PublisherId::Byte(_)) => 0,
            Some(PublisherId::UInt16(_)) => 1,
            Some(PublisherId::UInt32(_)) => 2,
            Some(PublisherId::UInt64(_)) => 3,
            Some(PublisherId::String(_)) => 4,
        };
        let ext1 = id_type
            | u8::from(self.dataset_class_id.is_some()) << 3
            | u8::from(self.timestamp.is_some()) << 5
            | u8::from(self.picoseconds.is_some()) << 6
            | u8::from(ext2 != 0) << 7;
        let payload_header = match chunk {
            Some(c) => c.writer_id.is_some(),
            None => self.payload_header && kind == 0,
        };
        let flags = 1
            | u8::from(self.publisher_id.is_some()) << 4
            | u8::from(self.group.is_some()) << 5
            | u8::from(payload_header) << 6
            | u8::from(ext1 != 0) << 7;
        let mut w = Writer::new();
        w.u8(flags);
        if ext1 != 0 {
            w.u8(ext1);
        }
        if ext2 != 0 {
            w.u8(ext2);
        }
        match &self.publisher_id {
            None => {}
            Some(PublisherId::Byte(v)) => w.u8(*v),
            Some(PublisherId::UInt16(v)) => w.u16(*v),
            Some(PublisherId::UInt32(v)) => w.u32(*v),
            Some(PublisherId::UInt64(v)) => w.u64(*v),
            Some(PublisherId::String(v)) => w.string(v)?,
        }
        if let Some(id) = &self.dataset_class_id {
            id.write(&mut w);
        }
        if let Some(g) = &self.group {
            w.u8(u8::from(g.writer_group_id.is_some())
                | u8::from(g.group_version.is_some()) << 1
                | u8::from(g.network_message_number.is_some()) << 2
                | u8::from(g.sequence_number.is_some()) << 3);
            if let Some(v) = g.writer_group_id {
                w.u16(v);
            }
            if let Some(v) = g.group_version {
                w.u32(v);
            }
            if let Some(v) = g.network_message_number {
                w.u16(v);
            }
            if let Some(v) = g.sequence_number {
                w.u16(v);
            }
        }
        let messages = match &self.body {
            Body::DataSets(messages) => messages.as_slice(),
            _ => &[],
        };
        if let Some(id) = chunk.and_then(|c| c.writer_id) {
            w.u16(id);
        } else if payload_header {
            if messages.is_empty() || messages.len() > MOST_MESSAGES {
                return Err(Error::encode(format!(
                    "a payload header names 1 to {MOST_MESSAGES} messages, not {}",
                    messages.len()
                )));
            }
            w.u8(messages.len() as u8);
            for m in messages {
                let id = m.writer_id.ok_or_else(|| {
                    Error::encode("a message in a payload header needs its writer id")
                })?;
                w.u16(id);
            }
        }
        if let Some(t) = self.timestamp {
            w.i64(t.0);
        }
        if let Some(p) = self.picoseconds {
            w.u16(p);
        }
        if !self.promoted_fields.is_empty() {
            let mut fields = Writer::new();
            for f in &self.promoted_fields {
                f.write(&mut fields)?;
            }
            let size = u16::try_from(fields.out.len())
                .map_err(|_| Error::encode("the promoted fields are over 65535 bytes"))?;
            w.u16(size);
            w.bytes(&fields.out);
        }
        match &self.body {
            Body::DataSets(messages) => write_payload(&mut w, messages, payload_header)?,
            Body::DiscoveryRequest(request) => request.write(&mut w)?,
            Body::DiscoveryResponse(response) => response.write(&mut w)?,
            Body::Chunk(c) => c.write(&mut w)?,
            Body::Secured => unreachable!("refused above"),
        }
        Ok(w.out)
    }
}

fn read_security(r: &mut Reader) -> Result<SecurityHeader> {
    let flags = r.u8("the security header")?;
    let token_id = r.u32()?;
    let n = usize::from(r.u8("the security header")?);
    let nonce = r.take(n, "the security nonce")?.to_vec();
    let footer_size = (flags & 0x04 != 0).then(|| r.u16()).transpose()?;
    Ok(SecurityHeader {
        signed: flags & 0x01 != 0,
        encrypted: flags & 0x02 != 0,
        force_key_reset: flags & 0x08 != 0,
        token_id,
        nonce,
        footer_size,
    })
}

/// The data set messages: sized one by one when there are more than one.
fn read_payload(r: &mut Reader, writer_ids: &[u16]) -> Result<Vec<DataSetMessage>> {
    if writer_ids.len() <= 1 {
        if r.is_empty() && writer_ids.is_empty() {
            return Ok(Vec::new());
        }
        return Ok(vec![DataSetMessage::read(r, writer_ids.first().copied())?]);
    }
    let mut sizes = Vec::with_capacity(writer_ids.len());
    for _ in writer_ids {
        sizes.push(usize::from(r.u16()?));
    }
    let mut messages = Vec::with_capacity(writer_ids.len());
    for (id, size) in writer_ids.iter().zip(sizes) {
        if size == 0 {
            return Err(Error::invalid("a data set message has the size 0"));
        }
        let mut part = r.part(size, "a data set message")?;
        messages.push(DataSetMessage::read(&mut part, Some(*id))?);
    }
    Ok(messages)
}

fn write_payload(w: &mut Writer, messages: &[DataSetMessage], sized: bool) -> Result<()> {
    if messages.len() == 1 || !sized {
        if messages.len() > 1 {
            return Err(Error::encode(
                "more than one data set message needs a payload header",
            ));
        }
        for m in messages {
            m.write(w)?;
        }
        return Ok(());
    }
    let mut parts = Vec::with_capacity(messages.len());
    for m in messages {
        let mut part = Writer::new();
        m.write(&mut part)?;
        let size = u16::try_from(part.out.len())
            .map_err(|_| Error::encode("a data set message is over 65535 bytes"))?;
        w.u16(size);
        parts.push(part.out);
    }
    for part in parts {
        w.bytes(&part);
    }
    Ok(())
}
