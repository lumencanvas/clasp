//! OPC UA PubSub (Part 14): the messages a publisher sends without a
//! session, over UDP multicast or through an MQTT broker, and the
//! metadata that says what their fields are.
//!
//! The crate reads and writes the two message mappings and does no I/O
//! of its own: hand it what a socket or a broker gave you.
//!
//! - UADP, the binary mapping: [`NetworkMessage::decode`] reads a
//!   datagram's publisher, writer group and data set messages, in each of
//!   the three field encodings (Variant, DataValue and RawData), as key
//!   frames, delta frames, events or keep alives, and discovery messages.
//!   A RawData key frame is read against the data set's metadata with
//!   [`DataSetMessage::values`]; the metadata comes in a discovery
//!   announcement, which [`DiscoveryRequest::metadata`] asks for.
//! - JSON, the broker mapping ([`json::decode`], feature `json`): fields by
//!   name, as plain JSON, whichever of the forms of versions 1.04 and 1.05
//!   a publisher sends.
//!
//! ```
//! use opcua_pubsub::{Body, NetworkMessage, Variant};
//!
//! // A datagram from open62541's publisher example: publisher 2234,
//! // writer group 100, writer 62541, one DateTime field.
//! let datagram = [
//!     0xf1, 0x01, 0xba, 0x08, 0x01, 0x64, 0x00, 0x01, 0x4d, 0xf4, 0xe1, 0x10, 0x10, 0x54,
//!     0xc2, 0x94, 0x9f, 0x3a, 0xd7, 0x01, 0xb4, 0x20, 0x5f, 0x69, 0x84, 0x1e, 0x5f, 0x69,
//!     0x01, 0x00, 0x0d, 0x76, 0x57, 0xc2, 0x94, 0x9f, 0x3a, 0xd7, 0x01,
//! ];
//! let message = NetworkMessage::decode(&datagram)?;
//! assert_eq!(message.publisher_id.unwrap().to_string(), "2234");
//! let Body::DataSets(sets) = &message.body else { panic!() };
//! assert_eq!(sets[0].writer_id, Some(62541));
//! # Ok::<(), opcua_pubsub::Error>(())
//! ```
//!
//! A message too large for one datagram goes in chunks:
//! [`NetworkMessage::split`] makes them and a [`Reassembler`] puts them
//! back together, in whatever order they come. Secured messages (signed
//! or encrypted with keys from a security key service) read as far as
//! their header, as [`Body::Secured`]. Every length a message gives is
//! checked against what is left of it before anything is kept, so a
//! stranger's datagram cannot make a reader allocate more than it sent.

#![forbid(unsafe_code)]

mod binary;
mod chunk;
mod dataset;
mod discovery;
mod error;
#[cfg(feature = "json")]
pub mod json;
mod message;
mod metadata;
mod status_names;
mod time;
mod types;
mod variant;

pub use chunk::{Chunk, Chunked, Limits, Reassembler};
pub use dataset::{raw_fields, DataSetMessage, FieldEncoding, Fields, MessageKind};
pub use discovery::{information, DiscoveryRequest, DiscoveryResponse};
pub use error::{Error, Result};
pub use message::{Body, GroupHeader, NetworkMessage, PublisherId, SecurityHeader, MOST_MESSAGES};
pub use metadata::{
    ConfigurationVersion, DataSetMetaData, EnumDescription, EnumField, FieldMetaData,
    SimpleTypeDescription, StructureDescription, StructureField, TypeDescriptions, MOST_FIELDS,
};
pub use time::DateTime;
pub use types::{
    BuiltinType, ExpandedNodeId, ExtensionBody, ExtensionObject, Guid, Identifier, LocalizedText,
    NodeId, QualifiedName, StatusCode,
};
pub use variant::{Array, DataValue, DiagnosticInfo, Variant};

#[cfg(test)]
mod chunk_tests;
#[cfg(test)]
mod tests;
