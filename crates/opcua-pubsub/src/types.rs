//! OPC UA's built-in types other than numbers and Variant (Part 6,
//! 5.2.2): GUIDs, status codes, node ids, names and texts, and extension
//! objects, each with its binary encoding.

use std::fmt;

use crate::binary::{Reader, Writer};
use crate::error::{Error, Result};
use crate::status_names::NAMES;

/// The built-in types a Variant or a field can be (Part 6, 5.1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BuiltinType {
    Boolean = 1,
    SByte = 2,
    Byte = 3,
    Int16 = 4,
    UInt16 = 5,
    Int32 = 6,
    UInt32 = 7,
    Int64 = 8,
    UInt64 = 9,
    Float = 10,
    Double = 11,
    String = 12,
    DateTime = 13,
    Guid = 14,
    ByteString = 15,
    XmlElement = 16,
    NodeId = 17,
    ExpandedNodeId = 18,
    StatusCode = 19,
    QualifiedName = 20,
    LocalizedText = 21,
    ExtensionObject = 22,
    DataValue = 23,
    Variant = 24,
    DiagnosticInfo = 25,
}

impl BuiltinType {
    const ALL: [BuiltinType; 25] = [
        BuiltinType::Boolean,
        BuiltinType::SByte,
        BuiltinType::Byte,
        BuiltinType::Int16,
        BuiltinType::UInt16,
        BuiltinType::Int32,
        BuiltinType::UInt32,
        BuiltinType::Int64,
        BuiltinType::UInt64,
        BuiltinType::Float,
        BuiltinType::Double,
        BuiltinType::String,
        BuiltinType::DateTime,
        BuiltinType::Guid,
        BuiltinType::ByteString,
        BuiltinType::XmlElement,
        BuiltinType::NodeId,
        BuiltinType::ExpandedNodeId,
        BuiltinType::StatusCode,
        BuiltinType::QualifiedName,
        BuiltinType::LocalizedText,
        BuiltinType::ExtensionObject,
        BuiltinType::DataValue,
        BuiltinType::Variant,
        BuiltinType::DiagnosticInfo,
    ];

    /// The type with this id, 1 to 25.
    pub fn from_id(id: u8) -> Option<BuiltinType> {
        Self::ALL.get(usize::from(id).checked_sub(1)?).copied()
    }

    /// The type's id on the wire.
    pub fn id(self) -> u8 {
        self as u8
    }

    /// The type's name as the standard writes it.
    pub fn name(self) -> &'static str {
        match self {
            BuiltinType::Boolean => "Boolean",
            BuiltinType::SByte => "SByte",
            BuiltinType::Byte => "Byte",
            BuiltinType::Int16 => "Int16",
            BuiltinType::UInt16 => "UInt16",
            BuiltinType::Int32 => "Int32",
            BuiltinType::UInt32 => "UInt32",
            BuiltinType::Int64 => "Int64",
            BuiltinType::UInt64 => "UInt64",
            BuiltinType::Float => "Float",
            BuiltinType::Double => "Double",
            BuiltinType::String => "String",
            BuiltinType::DateTime => "DateTime",
            BuiltinType::Guid => "Guid",
            BuiltinType::ByteString => "ByteString",
            BuiltinType::XmlElement => "XmlElement",
            BuiltinType::NodeId => "NodeId",
            BuiltinType::ExpandedNodeId => "ExpandedNodeId",
            BuiltinType::StatusCode => "StatusCode",
            BuiltinType::QualifiedName => "QualifiedName",
            BuiltinType::LocalizedText => "LocalizedText",
            BuiltinType::ExtensionObject => "ExtensionObject",
            BuiltinType::DataValue => "DataValue",
            BuiltinType::Variant => "Variant",
            BuiltinType::DiagnosticInfo => "DiagnosticInfo",
        }
    }
}

impl fmt::Display for BuiltinType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A GUID, in the parts OPC UA encodes it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl Guid {
    /// Read `aabbccdd-1122-3344-5566-778899aabbcc`, braces allowed.
    pub fn parse(text: &str) -> Option<Guid> {
        let text = text.trim().trim_start_matches('{').trim_end_matches('}');
        let hex: String = text.chars().filter(|c| *c != '-').collect();
        let dashes = text.chars().filter(|c| *c == '-').count();
        if hex.len() != 32 || dashes != 4 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok();
        let mut data4 = [0u8; 8];
        for (i, b) in data4.iter_mut().enumerate() {
            *b = byte(8 + i)?;
        }
        Some(Guid {
            data1: u32::from_str_radix(&hex[0..8], 16).ok()?,
            data2: u16::from_str_radix(&hex[8..12], 16).ok()?,
            data3: u16::from_str_radix(&hex[12..16], 16).ok()?,
            data4,
        })
    }

    pub(crate) fn read(r: &mut Reader) -> Result<Guid> {
        let data1 = r.u32()?;
        let data2 = r.u16()?;
        let data3 = r.u16()?;
        let mut data4 = [0u8; 8];
        data4.copy_from_slice(r.take(8, "a Guid")?);
        Ok(Guid {
            data1,
            data2,
            data3,
            data4,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) {
        w.u32(self.data1);
        w.u16(self.data2);
        w.u16(self.data3);
        w.bytes(&self.data4);
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = &self.data4;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.data1, self.data2, self.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
        )
    }
}

/// A status code: good, uncertain or bad, and why (Part 4, 7.39).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct StatusCode(pub u32);

impl StatusCode {
    pub const GOOD: StatusCode = StatusCode(0);

    pub fn is_good(&self) -> bool {
        self.0 >> 30 == 0
    }

    pub fn is_uncertain(&self) -> bool {
        self.0 >> 30 == 1
    }

    pub fn is_bad(&self) -> bool {
        self.0 >> 30 >= 2
    }

    /// The code's name in the standard (`BadSensorFailure`), when it has
    /// one. The low 16 bits (limits, overflow) do not change the name.
    pub fn name(&self) -> Option<&'static str> {
        let code = self.0 & 0xFFFF_0000;
        NAMES
            .binary_search_by_key(&code, |(c, _)| *c)
            .ok()
            .map(|i| NAMES[i].1)
    }
}

impl fmt::Display for StatusCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) if self.0 & 0xFFFF == 0 => f.write_str(name),
            Some(name) => write!(f, "{name} (0x{:08X})", self.0),
            None => write!(f, "0x{:08X}", self.0),
        }
    }
}

/// What a node id names its node by.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Identifier {
    Numeric(u32),
    String(String),
    Guid(Guid),
    Opaque(Vec<u8>),
}

/// A node id (Part 6, 5.2.2.9).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NodeId {
    pub namespace: u16,
    pub identifier: Identifier,
}

impl NodeId {
    /// A numeric id in namespace 0, as the standard's types are.
    pub fn numeric(namespace: u16, id: u32) -> NodeId {
        NodeId {
            namespace,
            identifier: Identifier::Numeric(id),
        }
    }

    pub fn null() -> NodeId {
        NodeId::numeric(0, 0)
    }

    pub fn is_null(&self) -> bool {
        self.namespace == 0 && self.identifier == Identifier::Numeric(0)
    }

    /// A node id and the flags of an expanded one.
    fn read_with_flags(r: &mut Reader) -> Result<(NodeId, u8)> {
        let encoding = r.u8("a NodeId")?;
        let flags = encoding & 0xC0;
        let (namespace, identifier) = match encoding & 0x3F {
            0x00 => (0, Identifier::Numeric(u32::from(r.u8("a NodeId")?))),
            0x01 => (
                u16::from(r.u8("a NodeId")?),
                Identifier::Numeric(u32::from(r.u16()?)),
            ),
            0x02 => (r.u16()?, Identifier::Numeric(r.u32()?)),
            0x03 => (r.u16()?, Identifier::String(r.string("a NodeId")?)),
            0x04 => (r.u16()?, Identifier::Guid(Guid::read(r)?)),
            0x05 => (
                r.u16()?,
                Identifier::Opaque(r.byte_string("a NodeId")?.unwrap_or_default()),
            ),
            other => {
                return Err(Error::invalid(format!(
                    "a NodeId has the encoding 0x{other:02X}"
                )))
            }
        };
        Ok((
            NodeId {
                namespace,
                identifier,
            },
            flags,
        ))
    }

    pub(crate) fn read(r: &mut Reader) -> Result<NodeId> {
        let (node, flags) = NodeId::read_with_flags(r)?;
        if flags != 0 {
            return Err(Error::invalid(
                "a NodeId has the flags of an ExpandedNodeId",
            ));
        }
        Ok(node)
    }

    fn write_with_flags(&self, w: &mut Writer, flags: u8) -> Result<()> {
        match &self.identifier {
            Identifier::Numeric(id) if self.namespace == 0 && *id <= 0xFF => {
                w.u8(flags);
                w.u8(*id as u8);
            }
            Identifier::Numeric(id) if self.namespace <= 0xFF && *id <= 0xFFFF => {
                w.u8(flags | 0x01);
                w.u8(self.namespace as u8);
                w.u16(*id as u16);
            }
            Identifier::Numeric(id) => {
                w.u8(flags | 0x02);
                w.u16(self.namespace);
                w.u32(*id);
            }
            Identifier::String(s) => {
                w.u8(flags | 0x03);
                w.u16(self.namespace);
                w.string(s)?;
            }
            Identifier::Guid(g) => {
                w.u8(flags | 0x04);
                w.u16(self.namespace);
                g.write(w);
            }
            Identifier::Opaque(b) => {
                w.u8(flags | 0x05);
                w.u16(self.namespace);
                w.byte_string(b)?;
            }
        }
        Ok(())
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        self.write_with_flags(w, 0)
    }
}

impl Default for NodeId {
    fn default() -> NodeId {
        NodeId::null()
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.namespace != 0 {
            write!(f, "ns={};", self.namespace)?;
        }
        match &self.identifier {
            Identifier::Numeric(id) => write!(f, "i={id}"),
            Identifier::String(s) => write!(f, "s={s}"),
            Identifier::Guid(g) => write!(f, "g={g}"),
            Identifier::Opaque(b) => write!(f, "b={}", base64(b)),
        }
    }
}

/// A node id that may name another server's namespace by URI.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExpandedNodeId {
    pub node: NodeId,
    pub namespace_uri: Option<String>,
    pub server_index: u32,
}

impl ExpandedNodeId {
    pub(crate) fn read(r: &mut Reader) -> Result<ExpandedNodeId> {
        let (node, flags) = NodeId::read_with_flags(r)?;
        let namespace_uri = if flags & 0x80 != 0 {
            r.optional_string("an ExpandedNodeId")?
        } else {
            None
        };
        let server_index = if flags & 0x40 != 0 { r.u32()? } else { 0 };
        Ok(ExpandedNodeId {
            node,
            namespace_uri,
            server_index,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        let mut flags = 0;
        if self.namespace_uri.is_some() {
            flags |= 0x80;
        }
        if self.server_index != 0 {
            flags |= 0x40;
        }
        self.node.write_with_flags(w, flags)?;
        if let Some(uri) = &self.namespace_uri {
            w.string(uri)?;
        }
        if self.server_index != 0 {
            w.u32(self.server_index);
        }
        Ok(())
    }
}

/// A name qualified by its namespace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct QualifiedName {
    pub namespace: u16,
    pub name: String,
}

impl QualifiedName {
    pub(crate) fn read(r: &mut Reader) -> Result<QualifiedName> {
        Ok(QualifiedName {
            namespace: r.u16()?,
            name: r.string("a QualifiedName")?,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        w.u16(self.namespace);
        w.string(&self.name)
    }
}

/// A text and the locale it is in.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct LocalizedText {
    pub locale: Option<String>,
    pub text: Option<String>,
}

impl LocalizedText {
    pub fn new(text: &str) -> LocalizedText {
        LocalizedText {
            locale: None,
            text: Some(text.to_string()),
        }
    }

    pub(crate) fn read(r: &mut Reader) -> Result<LocalizedText> {
        let mask = r.u8("a LocalizedText")?;
        let locale = if mask & 0x01 != 0 {
            Some(r.string("a LocalizedText")?)
        } else {
            None
        };
        let text = if mask & 0x02 != 0 {
            Some(r.string("a LocalizedText")?)
        } else {
            None
        };
        Ok(LocalizedText { locale, text })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        w.u8(u8::from(self.locale.is_some()) | u8::from(self.text.is_some()) << 1);
        if let Some(locale) = &self.locale {
            w.string(locale)?;
        }
        if let Some(text) = &self.text {
            w.string(text)?;
        }
        Ok(())
    }
}

/// What an extension object carries.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExtensionBody {
    None,
    Binary(Vec<u8>),
    Xml(String),
}

/// A structure of a type this crate does not know, kept as its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExtensionObject {
    pub type_id: NodeId,
    pub body: ExtensionBody,
}

impl ExtensionObject {
    pub(crate) fn read(r: &mut Reader) -> Result<ExtensionObject> {
        let type_id = NodeId::read(r)?;
        let body = match r.u8("an ExtensionObject")? {
            0 => ExtensionBody::None,
            1 => ExtensionBody::Binary(r.byte_string("an ExtensionObject")?.unwrap_or_default()),
            2 => ExtensionBody::Xml(r.string("an ExtensionObject")?),
            other => {
                return Err(Error::invalid(format!(
                    "an ExtensionObject has the encoding {other}"
                )))
            }
        };
        Ok(ExtensionObject { type_id, body })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        self.type_id.write(w)?;
        match &self.body {
            ExtensionBody::None => w.u8(0),
            ExtensionBody::Binary(b) => {
                w.u8(1);
                w.byte_string(b)?;
            }
            ExtensionBody::Xml(x) => {
                w.u8(2);
                w.string(x)?;
            }
        }
        Ok(())
    }
}

/// Standard base64, for opaque node ids.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_codes() {
        assert!(StatusCode(0).is_good());
        assert!(StatusCode(0x4000_0000).is_uncertain());
        assert!(StatusCode(0x808C_0000).is_bad());
        assert_eq!(StatusCode(0x808C_0000).to_string(), "BadSensorFailure");
        assert_eq!(
            StatusCode(0x4090_0400).to_string(),
            "UncertainLastUsableValue (0x40900400)"
        );
        assert_eq!(StatusCode(0x8FFF_0000).to_string(), "0x8FFF0000");
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn guids_and_node_ids() {
        let g = Guid::parse("aabbccdd-1122-3344-5566-778899aabbcc").unwrap();
        assert_eq!(g.to_string(), "aabbccdd-1122-3344-5566-778899aabbcc");
        let mut w = Writer::new();
        g.write(&mut w);
        assert_eq!(
            w.out,
            [
                0xdd, 0xcc, 0xbb, 0xaa, 0x22, 0x11, 0x44, 0x33, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa,
                0xbb, 0xcc
            ]
        );
        for node in [
            NodeId::numeric(0, 11),
            NodeId::numeric(2, 1000),
            NodeId::numeric(300, 70000),
            NodeId {
                namespace: 2,
                identifier: Identifier::String("Line1.Temp".into()),
            },
            NodeId {
                namespace: 1,
                identifier: Identifier::Opaque(vec![1, 2, 3, 4]),
            },
        ] {
            let mut w = Writer::new();
            node.write(&mut w).unwrap();
            assert_eq!(NodeId::read(&mut Reader::new(&w.out)).unwrap(), node);
        }
        assert_eq!(NodeId::numeric(0, 11).to_string(), "i=11");
        let opaque = NodeId {
            namespace: 1,
            identifier: Identifier::Opaque(vec![1, 2, 3, 4]),
        };
        assert_eq!(opaque.to_string(), "ns=1;b=AQIDBA==");
    }
}
