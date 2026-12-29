//! The UADP DataSetMessage (Part 14, 7.2.4.5): one sample of a data set,
//! as a key frame of every field, a delta frame of those that changed,
//! an event, or a keep alive.

use crate::binary::{Reader, Writer};
use crate::error::{Error, Result};
use crate::metadata::{DataSetMetaData, FieldMetaData};
use crate::time::DateTime;
use crate::types::{BuiltinType, StatusCode};
use crate::variant::{Array, DataValue, Variant};

/// How a message's fields are encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldEncoding {
    /// Each field a Variant, which says its type.
    Variant,
    /// Each field bare: the metadata says what it is.
    RawData,
    /// Each field a DataValue, with its status and times.
    DataValue,
}

/// What a DataSetMessage is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageKind {
    KeyFrame,
    DeltaFrame,
    Event,
    KeepAlive,
}

/// A message's fields.
#[derive(Debug, Clone, PartialEq)]
pub enum Fields {
    /// None sent: a keep alive, or a message marked not valid.
    None,
    /// Every field in order: a key frame or an event.
    Values(Vec<DataValue>),
    /// The fields that changed, by index: a delta frame.
    Changes(Vec<(u16, DataValue)>),
    /// A RawData key frame, to read with [`DataSetMessage::values`].
    Raw(Vec<u8>),
}

/// One data set sample.
#[derive(Debug, Clone, PartialEq)]
pub struct DataSetMessage {
    /// From the network message's payload header, when it has one.
    pub writer_id: Option<u16>,
    /// A message not valid carries nothing to use.
    pub valid: bool,
    pub encoding: FieldEncoding,
    pub kind: MessageKind,
    pub sequence: Option<u16>,
    pub timestamp: Option<DateTime>,
    pub picoseconds: Option<u16>,
    /// The whole message's status; the wire carries its top 16 bits.
    pub status: Option<StatusCode>,
    pub major_version: Option<u32>,
    pub minor_version: Option<u32>,
    pub fields: Fields,
}

impl DataSetMessage {
    /// A valid key frame of Variant fields.
    pub fn key_frame(writer_id: u16, values: Vec<Variant>) -> DataSetMessage {
        DataSetMessage {
            writer_id: Some(writer_id),
            valid: true,
            encoding: FieldEncoding::Variant,
            kind: MessageKind::KeyFrame,
            sequence: None,
            timestamp: None,
            picoseconds: None,
            status: None,
            major_version: None,
            minor_version: None,
            fields: Fields::Values(values.into_iter().map(DataValue::of).collect()),
        }
    }

    /// Read one message from `r`, which ends where the message does when
    /// its size was given.
    pub(crate) fn read(r: &mut Reader, writer_id: Option<u16>) -> Result<DataSetMessage> {
        let flags1 = r.u8("a DataSetMessage header")?;
        let flags2 = if flags1 & 0x80 != 0 {
            r.u8("a DataSetMessage header")?
        } else {
            0
        };
        let encoding = match (flags1 >> 1) & 0x03 {
            0 => FieldEncoding::Variant,
            1 => FieldEncoding::RawData,
            2 => FieldEncoding::DataValue,
            _ => return Err(Error::invalid("a DataSetMessage has the field encoding 3")),
        };
        let kind = match flags2 & 0x0F {
            0 => MessageKind::KeyFrame,
            1 => MessageKind::DeltaFrame,
            2 => MessageKind::Event,
            3 => MessageKind::KeepAlive,
            other => {
                return Err(Error::unsupported(format!(
                    "a DataSetMessage of type {other}"
                )))
            }
        };
        let sequence = (flags1 & 0x08 != 0).then(|| r.u16()).transpose()?;
        let timestamp = (flags2 & 0x10 != 0)
            .then(|| r.i64())
            .transpose()?
            .map(DateTime);
        let picoseconds = (flags2 & 0x20 != 0).then(|| r.u16()).transpose()?;
        let status = (flags1 & 0x10 != 0)
            .then(|| r.u16())
            .transpose()?
            .map(|s| StatusCode(u32::from(s) << 16));
        let major_version = (flags1 & 0x20 != 0).then(|| r.u32()).transpose()?;
        let minor_version = (flags1 & 0x40 != 0).then(|| r.u32()).transpose()?;
        let valid = flags1 & 0x01 != 0;
        let fields = if !valid || kind == MessageKind::KeepAlive {
            r.rest();
            Fields::None
        } else {
            read_fields(r, encoding, kind)?
        };
        Ok(DataSetMessage {
            writer_id,
            valid,
            encoding,
            kind,
            sequence,
            timestamp,
            picoseconds,
            status,
            major_version,
            minor_version,
            fields,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        let kind = match self.kind {
            MessageKind::KeyFrame => 0,
            MessageKind::DeltaFrame => 1,
            MessageKind::Event => 2,
            MessageKind::KeepAlive => 3,
        };
        let encoding = match self.encoding {
            FieldEncoding::Variant => 0,
            FieldEncoding::RawData => 1,
            FieldEncoding::DataValue => 2,
        };
        let flags2 = kind
            | u8::from(self.timestamp.is_some()) << 4
            | u8::from(self.picoseconds.is_some()) << 5;
        let flags1 = u8::from(self.valid)
            | encoding << 1
            | u8::from(self.sequence.is_some()) << 3
            | u8::from(self.status.is_some()) << 4
            | u8::from(self.major_version.is_some()) << 5
            | u8::from(self.minor_version.is_some()) << 6
            | u8::from(flags2 != 0) << 7;
        w.u8(flags1);
        if flags2 != 0 {
            w.u8(flags2);
        }
        if let Some(s) = self.sequence {
            w.u16(s);
        }
        if let Some(t) = self.timestamp {
            w.i64(t.0);
        }
        if let Some(p) = self.picoseconds {
            w.u16(p);
        }
        if let Some(s) = self.status {
            w.u16((s.0 >> 16) as u16);
        }
        if let Some(v) = self.major_version {
            w.u32(v);
        }
        if let Some(v) = self.minor_version {
            w.u32(v);
        }
        match (&self.fields, self.encoding) {
            (Fields::None, _) => {}
            (Fields::Raw(bytes), FieldEncoding::RawData) => w.bytes(bytes),
            (Fields::Raw(_), _) => {
                return Err(Error::encode("raw fields need the RawData encoding"))
            }
            (_, FieldEncoding::RawData) => {
                return Err(Error::encode(
                    "a RawData message's fields are written with raw_fields",
                ))
            }
            (Fields::Values(values), encoding) => {
                count(w, values.len())?;
                for v in values {
                    write_field(w, v, encoding)?;
                }
            }
            (Fields::Changes(changes), encoding) => {
                count(w, changes.len())?;
                for (index, v) in changes {
                    w.u16(*index);
                    write_field(w, v, encoding)?;
                }
            }
        }
        Ok(())
    }

    /// The fields of a key frame or an event, in the data set's order:
    /// read by the data set's metadata when they are RawData, as they came
    /// otherwise. A delta frame's changes are in [`Self::fields`], and a
    /// keep alive has none.
    pub fn values(&self, metadata: &DataSetMetaData) -> Result<Vec<DataValue>> {
        match &self.fields {
            Fields::Raw(bytes) if metadata.fields.is_empty() && !bytes.is_empty() => Err(
                Error::invalid("RawData fields cannot be read without the data set's metadata"),
            ),
            Fields::Raw(bytes) => {
                let mut r = Reader::new(bytes);
                metadata
                    .fields
                    .iter()
                    .map(|f| Ok(DataValue::of(read_raw(&mut r, f)?)))
                    .collect()
            }
            Fields::Values(values) => Ok(values.clone()),
            Fields::Changes(_) | Fields::None => Ok(Vec::new()),
        }
    }
}

/// The RawData bytes of values laid out as the metadata says.
pub fn raw_fields(values: &[Variant], metadata: &DataSetMetaData) -> Result<Vec<u8>> {
    if values.len() != metadata.fields.len() {
        return Err(Error::encode(format!(
            "{} values for {} fields",
            values.len(),
            metadata.fields.len()
        )));
    }
    let mut w = Writer::new();
    for (value, field) in values.iter().zip(&metadata.fields) {
        match value {
            Variant::Array(a) => {
                let dims = if a.dimensions.is_empty() {
                    vec![a.values.len() as u32]
                } else {
                    a.dimensions.clone()
                };
                for d in dims {
                    w.u32(d);
                }
                for v in &a.values {
                    write_raw_scalar(&mut w, v, field)?;
                }
            }
            scalar => write_raw_scalar(&mut w, scalar, field)?,
        }
    }
    Ok(w.out)
}

fn write_raw_scalar(w: &mut Writer, value: &Variant, field: &FieldMetaData) -> Result<()> {
    value.write_scalar(w)?;
    if field.max_string_length > 0 {
        if let Variant::String(s) | Variant::XmlElement(s) = value {
            pad(w, s.len(), field)?;
        } else if let Variant::ByteString(b) = value {
            pad(w, b.len(), field)?;
        }
    }
    Ok(())
}

fn pad(w: &mut Writer, len: usize, field: &FieldMetaData) -> Result<()> {
    let most = field.max_string_length as usize;
    if len > most {
        return Err(Error::encode(format!(
            "{} is longer than its {most} bytes",
            field.name
        )));
    }
    w.bytes(&vec![0; most - len]);
    Ok(())
}

fn count(w: &mut Writer, n: usize) -> Result<()> {
    let n = u16::try_from(n).map_err(|_| Error::encode("more than 65535 fields"))?;
    w.u16(n);
    Ok(())
}

fn write_field(w: &mut Writer, v: &DataValue, encoding: FieldEncoding) -> Result<()> {
    match encoding {
        FieldEncoding::DataValue => v.write(w),
        _ => v.value.write(w),
    }
}

fn read_fields(r: &mut Reader, encoding: FieldEncoding, kind: MessageKind) -> Result<Fields> {
    let field = |r: &mut Reader| -> Result<DataValue> {
        match encoding {
            FieldEncoding::DataValue => DataValue::read(r, 0),
            _ => Ok(DataValue::of(Variant::read(r, 0)?)),
        }
    };
    match (kind, encoding) {
        (MessageKind::DeltaFrame, FieldEncoding::RawData) => Err(Error::unsupported(
            "a RawData delta frame, which Part 14 does not define",
        )),
        (_, FieldEncoding::RawData) => Ok(Fields::Raw(r.rest().to_vec())),
        (MessageKind::DeltaFrame, _) => {
            let n = usize::from(r.u16()?);
            if n > r.remaining() / 3 {
                return Err(Error::invalid(format!(
                    "a delta frame says it holds {n} fields, more than it has room for"
                )));
            }
            let mut changes = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                let index = r.u16()?;
                changes.push((index, field(r)?));
            }
            Ok(Fields::Changes(changes))
        }
        _ => {
            let n = usize::from(r.u16()?);
            if n > r.remaining() {
                return Err(Error::invalid(format!(
                    "a key frame says it holds {n} fields, more than it has room for"
                )));
            }
            let mut values = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                values.push(field(r)?);
            }
            Ok(Fields::Values(values))
        }
    }
}

/// One RawData field.
fn read_raw(r: &mut Reader, field: &FieldMetaData) -> Result<Variant> {
    let ty = match field.builtin_type() {
        Some(BuiltinType::ExtensionObject) | None => {
            return Err(Error::unsupported(format!(
                "the field {:?} is a structure, which RawData sends without its type",
                field.name
            )))
        }
        Some(ty) => ty,
    };
    if field.value_rank == -1 {
        return read_raw_scalar(r, ty, field);
    }
    if field.value_rank < 1 {
        return Err(Error::unsupported(format!(
            "the field {:?} has no fixed shape (value rank {}), which RawData needs",
            field.name, field.value_rank
        )));
    }
    let rank = if field.array_dimensions.is_empty() {
        field.value_rank as usize
    } else {
        field.array_dimensions.len()
    };
    let mut dimensions = Vec::with_capacity(rank.min(8));
    let mut total: usize = 1;
    for _ in 0..rank {
        let d = r.u32()?;
        total = total.saturating_mul(d as usize);
        dimensions.push(d);
    }
    if total > r.remaining() {
        return Err(Error::invalid(format!(
            "the field {:?} says it holds {total} values, more than the message has room for",
            field.name
        )));
    }
    let mut values = Vec::with_capacity(total.min(1024));
    for _ in 0..total {
        values.push(read_raw_scalar(r, ty, field)?);
    }
    Ok(Variant::Array(Array {
        element: ty,
        values,
        dimensions: if rank > 1 { dimensions } else { Vec::new() },
    }))
}

fn read_raw_scalar(r: &mut Reader, ty: BuiltinType, field: &FieldMetaData) -> Result<Variant> {
    let padded = matches!(
        ty,
        BuiltinType::String | BuiltinType::ByteString | BuiltinType::XmlElement
    ) && field.max_string_length > 0;
    if !padded {
        return Variant::read_scalar(r, ty, 0);
    }
    // The padding follows the bytes as sent, so count those.
    let bytes = r.byte_string("a string")?.unwrap_or_default();
    let most = field.max_string_length as usize;
    if bytes.len() > most {
        return Err(Error::invalid(format!(
            "the field {:?} is longer than its {most} bytes",
            field.name
        )));
    }
    r.take(most - bytes.len(), "a string's padding")?;
    Ok(match ty {
        BuiltinType::ByteString => Variant::ByteString(bytes),
        BuiltinType::XmlElement => Variant::XmlElement(String::from_utf8_lossy(&bytes).into()),
        _ => Variant::String(String::from_utf8_lossy(&bytes).into()),
    })
}
