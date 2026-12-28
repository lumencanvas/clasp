//! Variant, DataValue and DiagnosticInfo (Part 6, 5.2.2.15 to 5.2.2.17):
//! a value that says its own type, a value with its status and times, and
//! the details of an error.

use crate::binary::{Reader, Writer, MOST_DEPTH};
use crate::error::{Error, Result};
use crate::time::DateTime;
use crate::types::{
    BuiltinType, ExpandedNodeId, ExtensionObject, Guid, LocalizedText, NodeId, QualifiedName,
    StatusCode,
};

/// A value of any built-in type, or an array of one. A null string or
/// byte string reads as an empty one.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Variant {
    #[default]
    Empty,
    Boolean(bool),
    SByte(i8),
    Byte(u8),
    Int16(i16),
    UInt16(u16),
    Int32(i32),
    UInt32(u32),
    Int64(i64),
    UInt64(u64),
    Float(f32),
    Double(f64),
    String(String),
    DateTime(DateTime),
    Guid(Guid),
    ByteString(Vec<u8>),
    XmlElement(String),
    NodeId(NodeId),
    ExpandedNodeId(ExpandedNodeId),
    StatusCode(StatusCode),
    QualifiedName(QualifiedName),
    LocalizedText(LocalizedText),
    ExtensionObject(ExtensionObject),
    DataValue(Box<DataValue>),
    /// Only inside an array of Variants.
    Variant(Box<Variant>),
    DiagnosticInfo(Box<DiagnosticInfo>),
    Array(Array),
}

/// An array of one built-in type, with its dimensions when it has more
/// than one (empty `dimensions` means one).
#[derive(Debug, Clone, PartialEq)]
pub struct Array {
    pub element: BuiltinType,
    pub values: Vec<Variant>,
    pub dimensions: Vec<u32>,
}

/// A value with its status and the times it was taken and served.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DataValue {
    pub value: Variant,
    pub status: Option<StatusCode>,
    pub source_timestamp: Option<DateTime>,
    pub source_picoseconds: Option<u16>,
    pub server_timestamp: Option<DateTime>,
    pub server_picoseconds: Option<u16>,
}

impl DataValue {
    /// A value with nothing else.
    pub fn of(value: Variant) -> DataValue {
        DataValue {
            value,
            ..DataValue::default()
        }
    }

    /// The status, good when none was sent.
    pub fn status(&self) -> StatusCode {
        self.status.unwrap_or(StatusCode::GOOD)
    }
}

/// The details of an error.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiagnosticInfo {
    pub symbolic_id: Option<i32>,
    pub namespace_uri: Option<i32>,
    pub localized_text: Option<i32>,
    pub locale: Option<i32>,
    pub additional_info: Option<String>,
    pub inner_status: Option<StatusCode>,
    pub inner: Option<Box<DiagnosticInfo>>,
}

impl Variant {
    /// The built-in type of the value, or of an array's elements; None
    /// when empty.
    pub fn builtin_type(&self) -> Option<BuiltinType> {
        Some(match self {
            Variant::Empty => return None,
            Variant::Boolean(_) => BuiltinType::Boolean,
            Variant::SByte(_) => BuiltinType::SByte,
            Variant::Byte(_) => BuiltinType::Byte,
            Variant::Int16(_) => BuiltinType::Int16,
            Variant::UInt16(_) => BuiltinType::UInt16,
            Variant::Int32(_) => BuiltinType::Int32,
            Variant::UInt32(_) => BuiltinType::UInt32,
            Variant::Int64(_) => BuiltinType::Int64,
            Variant::UInt64(_) => BuiltinType::UInt64,
            Variant::Float(_) => BuiltinType::Float,
            Variant::Double(_) => BuiltinType::Double,
            Variant::String(_) => BuiltinType::String,
            Variant::DateTime(_) => BuiltinType::DateTime,
            Variant::Guid(_) => BuiltinType::Guid,
            Variant::ByteString(_) => BuiltinType::ByteString,
            Variant::XmlElement(_) => BuiltinType::XmlElement,
            Variant::NodeId(_) => BuiltinType::NodeId,
            Variant::ExpandedNodeId(_) => BuiltinType::ExpandedNodeId,
            Variant::StatusCode(_) => BuiltinType::StatusCode,
            Variant::QualifiedName(_) => BuiltinType::QualifiedName,
            Variant::LocalizedText(_) => BuiltinType::LocalizedText,
            Variant::ExtensionObject(_) => BuiltinType::ExtensionObject,
            Variant::DataValue(_) => BuiltinType::DataValue,
            Variant::Variant(_) => BuiltinType::Variant,
            Variant::DiagnosticInfo(_) => BuiltinType::DiagnosticInfo,
            Variant::Array(a) => a.element,
        })
    }

    /// Read a Variant.
    pub(crate) fn read(r: &mut Reader, depth: u8) -> Result<Variant> {
        let depth = deeper(depth)?;
        let mask = r.u8("a Variant")?;
        let id = mask & 0x3F;
        if id == 0 {
            return Ok(Variant::Empty);
        }
        let element = BuiltinType::from_id(id)
            .ok_or_else(|| Error::invalid(format!("a Variant has the type id {id}")))?;
        if mask & 0x80 == 0 {
            if element == BuiltinType::Variant {
                return Err(Error::invalid(
                    "a Variant holds a Variant that is not in an array",
                ));
            }
            return Variant::read_scalar(r, element, depth);
        }
        let values = match r.length(1, "a Variant's array")? {
            None => Vec::new(),
            Some(n) => {
                let mut values = Vec::with_capacity(n);
                for _ in 0..n {
                    values.push(Variant::read_scalar(r, element, depth)?);
                }
                values
            }
        };
        let dimensions = if mask & 0x40 != 0 {
            r.array(4, "a Variant's array dimensions", |r| r.u32())?
        } else {
            Vec::new()
        };
        Ok(Variant::Array(Array {
            element,
            values,
            dimensions,
        }))
    }

    /// Read one value of a type known beforehand, as a RawData field or a
    /// Variant's element is.
    pub(crate) fn read_scalar(r: &mut Reader, ty: BuiltinType, depth: u8) -> Result<Variant> {
        Ok(match ty {
            BuiltinType::Boolean => Variant::Boolean(r.boolean("a Boolean")?),
            BuiltinType::SByte => Variant::SByte(r.u8("an SByte")? as i8),
            BuiltinType::Byte => Variant::Byte(r.u8("a Byte")?),
            BuiltinType::Int16 => Variant::Int16(r.i16()?),
            BuiltinType::UInt16 => Variant::UInt16(r.u16()?),
            BuiltinType::Int32 => Variant::Int32(r.i32()?),
            BuiltinType::UInt32 => Variant::UInt32(r.u32()?),
            BuiltinType::Int64 => Variant::Int64(r.i64()?),
            BuiltinType::UInt64 => Variant::UInt64(r.u64()?),
            BuiltinType::Float => Variant::Float(r.f32()?),
            BuiltinType::Double => Variant::Double(r.f64()?),
            BuiltinType::String => Variant::String(r.string("a String")?),
            BuiltinType::DateTime => Variant::DateTime(DateTime(r.i64()?)),
            BuiltinType::Guid => Variant::Guid(Guid::read(r)?),
            BuiltinType::ByteString => {
                Variant::ByteString(r.byte_string("a ByteString")?.unwrap_or_default())
            }
            BuiltinType::XmlElement => Variant::XmlElement(r.string("an XmlElement")?),
            BuiltinType::NodeId => Variant::NodeId(NodeId::read(r)?),
            BuiltinType::ExpandedNodeId => Variant::ExpandedNodeId(ExpandedNodeId::read(r)?),
            BuiltinType::StatusCode => Variant::StatusCode(StatusCode(r.u32()?)),
            BuiltinType::QualifiedName => Variant::QualifiedName(QualifiedName::read(r)?),
            BuiltinType::LocalizedText => Variant::LocalizedText(LocalizedText::read(r)?),
            BuiltinType::ExtensionObject => Variant::ExtensionObject(ExtensionObject::read(r)?),
            BuiltinType::DataValue => Variant::DataValue(Box::new(DataValue::read(r, depth)?)),
            BuiltinType::Variant => Variant::Variant(Box::new(Variant::read(r, depth)?)),
            BuiltinType::DiagnosticInfo => {
                Variant::DiagnosticInfo(Box::new(DiagnosticInfo::read(r, depth)?))
            }
        })
    }

    /// Write the Variant with its type.
    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        match self {
            Variant::Empty => w.u8(0),
            Variant::Array(a) => {
                let dims = !a.dimensions.is_empty();
                w.u8(a.element.id() | 0x80 | if dims { 0x40 } else { 0 });
                w.array(&a.values, "a Variant's array", |w, v| v.write_scalar(w))?;
                if dims {
                    w.array(&a.dimensions, "a Variant's array dimensions", |w, d| {
                        w.u32(*d);
                        Ok(())
                    })?;
                }
            }
            Variant::Variant(_) => {
                return Err(Error::encode("a Variant holds a Variant only in an array"))
            }
            scalar => {
                let ty = scalar.builtin_type().expect("not empty");
                w.u8(ty.id());
                scalar.write_scalar(w)?;
            }
        }
        Ok(())
    }

    /// Write the value without its type, as a RawData field or an array
    /// element is.
    pub(crate) fn write_scalar(&self, w: &mut Writer) -> Result<()> {
        match self {
            Variant::Empty => {
                return Err(Error::encode("an empty value has no encoding of its own"))
            }
            Variant::Boolean(v) => w.boolean(*v),
            Variant::SByte(v) => w.u8(*v as u8),
            Variant::Byte(v) => w.u8(*v),
            Variant::Int16(v) => w.i16(*v),
            Variant::UInt16(v) => w.u16(*v),
            Variant::Int32(v) => w.i32(*v),
            Variant::UInt32(v) => w.u32(*v),
            Variant::Int64(v) => w.i64(*v),
            Variant::UInt64(v) => w.u64(*v),
            Variant::Float(v) => w.f32(*v),
            Variant::Double(v) => w.f64(*v),
            Variant::String(v) | Variant::XmlElement(v) => w.string(v)?,
            Variant::DateTime(v) => w.i64(v.0),
            Variant::Guid(v) => v.write(w),
            Variant::ByteString(v) => w.byte_string(v)?,
            Variant::NodeId(v) => v.write(w)?,
            Variant::ExpandedNodeId(v) => v.write(w)?,
            Variant::StatusCode(v) => w.u32(v.0),
            Variant::QualifiedName(v) => v.write(w)?,
            Variant::LocalizedText(v) => v.write(w)?,
            Variant::ExtensionObject(v) => v.write(w)?,
            Variant::DataValue(v) => v.write(w)?,
            Variant::Variant(v) => v.write(w)?,
            Variant::DiagnosticInfo(v) => v.write(w)?,
            Variant::Array(_) => return Err(Error::encode("an array is not an element")),
        }
        Ok(())
    }
}

impl DataValue {
    pub(crate) fn read(r: &mut Reader, depth: u8) -> Result<DataValue> {
        let depth = deeper(depth)?;
        let mask = r.u8("a DataValue")?;
        let value = if mask & 0x01 != 0 {
            Variant::read(r, depth)?
        } else {
            Variant::Empty
        };
        let status = (mask & 0x02 != 0)
            .then(|| r.u32())
            .transpose()?
            .map(StatusCode);
        let source_timestamp = (mask & 0x04 != 0)
            .then(|| r.i64())
            .transpose()?
            .map(DateTime);
        let source_picoseconds = (mask & 0x10 != 0).then(|| r.u16()).transpose()?;
        let server_timestamp = (mask & 0x08 != 0)
            .then(|| r.i64())
            .transpose()?
            .map(DateTime);
        let server_picoseconds = (mask & 0x20 != 0).then(|| r.u16()).transpose()?;
        Ok(DataValue {
            value,
            status,
            source_timestamp,
            source_picoseconds,
            server_timestamp,
            server_picoseconds,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        let has_value = self.value != Variant::Empty;
        let mask = u8::from(has_value)
            | u8::from(self.status.is_some()) << 1
            | u8::from(self.source_timestamp.is_some()) << 2
            | u8::from(self.server_timestamp.is_some()) << 3
            | u8::from(self.source_picoseconds.is_some()) << 4
            | u8::from(self.server_picoseconds.is_some()) << 5;
        w.u8(mask);
        if has_value {
            self.value.write(w)?;
        }
        if let Some(s) = self.status {
            w.u32(s.0);
        }
        if let Some(t) = self.source_timestamp {
            w.i64(t.0);
        }
        if let Some(p) = self.source_picoseconds {
            w.u16(p);
        }
        if let Some(t) = self.server_timestamp {
            w.i64(t.0);
        }
        if let Some(p) = self.server_picoseconds {
            w.u16(p);
        }
        Ok(())
    }
}

impl DiagnosticInfo {
    pub(crate) fn read(r: &mut Reader, depth: u8) -> Result<DiagnosticInfo> {
        let depth = deeper(depth)?;
        let mask = r.u8("a DiagnosticInfo")?;
        let int = |bit: u8, r: &mut Reader| (mask & bit != 0).then(|| r.i32()).transpose();
        Ok(DiagnosticInfo {
            symbolic_id: int(0x01, r)?,
            namespace_uri: int(0x02, r)?,
            localized_text: int(0x04, r)?,
            locale: int(0x08, r)?,
            additional_info: if mask & 0x10 != 0 {
                Some(r.string("a DiagnosticInfo")?)
            } else {
                None
            },
            inner_status: (mask & 0x20 != 0)
                .then(|| r.u32())
                .transpose()?
                .map(StatusCode),
            inner: if mask & 0x40 != 0 {
                Some(Box::new(DiagnosticInfo::read(r, depth)?))
            } else {
                None
            },
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        let mask = u8::from(self.symbolic_id.is_some())
            | u8::from(self.namespace_uri.is_some()) << 1
            | u8::from(self.localized_text.is_some()) << 2
            | u8::from(self.locale.is_some()) << 3
            | u8::from(self.additional_info.is_some()) << 4
            | u8::from(self.inner_status.is_some()) << 5
            | u8::from(self.inner.is_some()) << 6;
        w.u8(mask);
        for v in [
            self.symbolic_id,
            self.namespace_uri,
            self.localized_text,
            self.locale,
        ]
        .into_iter()
        .flatten()
        {
            w.i32(v);
        }
        if let Some(info) = &self.additional_info {
            w.string(info)?;
        }
        if let Some(s) = self.inner_status {
            w.u32(s.0);
        }
        if let Some(inner) = &self.inner {
            inner.write(w)?;
        }
        Ok(())
    }
}

/// One level deeper, refused past the most.
fn deeper(depth: u8) -> Result<u8> {
    if depth >= MOST_DEPTH {
        return Err(Error::invalid(
            "values nest deeper than any real message does",
        ));
    }
    Ok(depth + 1)
}
