//! UADP discovery (Part 14, 7.2.4.6): a subscriber asks a publisher about
//! its data sets, and the publisher announces them, most usefully their
//! metadata, which names the fields and gives RawData its types.

use crate::binary::{Reader, Writer};
use crate::error::Result;
use crate::message::{Body, NetworkMessage};
use crate::metadata::DataSetMetaData;
use crate::types::StatusCode;

/// What a discovery message is about.
pub mod information {
    pub const PUBLISHER_ENDPOINTS: u8 = 1;
    pub const DATA_SET_METADATA: u8 = 2;
    pub const DATA_SET_WRITER_CONFIGURATION: u8 = 3;
    pub const APPLICATION_INFORMATION: u8 = 4;
    pub const PUBSUB_CONNECTION: u8 = 5;
    pub const PROBE: u8 = 6;
}

/// A request for information about data set writers (none named: all).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryRequest {
    pub information: u8,
    pub writer_ids: Vec<u16>,
}

impl DiscoveryRequest {
    /// A request for the metadata of these writers.
    pub fn metadata(writer_ids: Vec<u16>) -> DiscoveryRequest {
        DiscoveryRequest {
            information: information::DATA_SET_METADATA,
            writer_ids,
        }
    }

    /// The request as a network message of its own, from no publisher.
    pub fn into_message(self) -> NetworkMessage {
        NetworkMessage {
            publisher_id: None,
            dataset_class_id: None,
            group: None,
            payload_header: false,
            timestamp: None,
            picoseconds: None,
            promoted_fields: Vec::new(),
            security: None,
            body: Body::DiscoveryRequest(self),
        }
    }

    pub(crate) fn read(r: &mut Reader) -> Result<DiscoveryRequest> {
        let information = r.u8("a discovery request")?;
        let writer_ids = if r.is_empty() {
            Vec::new()
        } else {
            r.array(2, "a discovery request's writers", |r| r.u16())?
        };
        // A probe's filter follows; nothing here needs it.
        r.rest();
        Ok(DiscoveryRequest {
            information,
            writer_ids,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        w.u8(self.information);
        w.array(&self.writer_ids, "the writers", |w, id| {
            w.u16(*id);
            Ok(())
        })
    }
}

/// An announcement from a publisher.
#[derive(Debug, Clone, PartialEq)]
pub enum DiscoveryResponse {
    /// The metadata of one data set writer.
    MetaData {
        sequence: u16,
        writer_id: u16,
        metadata: Box<DataSetMetaData>,
        status: StatusCode,
    },
    /// Something else this crate does not read further.
    Other { information: u8, sequence: u16 },
}

impl DiscoveryResponse {
    /// The announcement's sequence number.
    pub fn sequence(&self) -> u16 {
        match self {
            DiscoveryResponse::MetaData { sequence, .. }
            | DiscoveryResponse::Other { sequence, .. } => *sequence,
        }
    }

    pub(crate) fn read(r: &mut Reader) -> Result<DiscoveryResponse> {
        let information = r.u8("a discovery response")?;
        let sequence = r.u16()?;
        if information != information::DATA_SET_METADATA {
            r.rest();
            return Ok(DiscoveryResponse::Other {
                information,
                sequence,
            });
        }
        let writer_id = r.u16()?;
        let metadata = Box::new(DataSetMetaData::read(r)?);
        let status = StatusCode(r.u32()?);
        Ok(DiscoveryResponse::MetaData {
            sequence,
            writer_id,
            metadata,
            status,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        match self {
            DiscoveryResponse::MetaData {
                sequence,
                writer_id,
                metadata,
                status,
            } => {
                w.u8(information::DATA_SET_METADATA);
                w.u16(*sequence);
                w.u16(*writer_id);
                metadata.write(w)?;
                w.u32(status.0);
            }
            DiscoveryResponse::Other {
                information,
                sequence,
            } => {
                w.u8(*information);
                w.u16(*sequence);
            }
        }
        Ok(())
    }
}
