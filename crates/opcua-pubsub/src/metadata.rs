//! DataSetMetaData (Part 14, 6.2.3.2): what a data set's fields are
//! called and what types they are. A RawData message cannot be read
//! without it; the other encodings only need it for names.

use crate::binary::{Reader, Writer};
use crate::error::{Error, Result};
use crate::types::{BuiltinType, ExtensionBody, Guid, LocalizedText, NodeId, QualifiedName};
use crate::variant::Variant;

/// The most fields metadata from the network may describe: more than any
/// publisher sends, and a bound on what a stranger can make a reader keep.
pub const MOST_FIELDS: usize = 4096;

/// A data set's layout version. A change of `major` changes the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ConfigurationVersion {
    pub major: u32,
    pub minor: u32,
}

impl ConfigurationVersion {
    pub(crate) fn read(r: &mut Reader) -> Result<ConfigurationVersion> {
        Ok(ConfigurationVersion {
            major: r.u32()?,
            minor: r.u32()?,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) {
        w.u32(self.major);
        w.u32(self.minor);
    }
}

/// One field of a data set. Its default is a scalar of no given type.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldMetaData {
    pub name: String,
    pub description: LocalizedText,
    /// Bit 0: the field is also promoted to the network message header.
    pub flags: u16,
    /// The built-in type the field is encoded as (0 when not given).
    pub builtin: u8,
    pub data_type: NodeId,
    /// -1 a scalar, 1 or more an array of that many dimensions.
    pub value_rank: i32,
    /// The largest length of each dimension, when fixed.
    pub array_dimensions: Vec<u32>,
    /// A string or byte string in RawData is padded to this length.
    pub max_string_length: u32,
    pub field_id: Guid,
    /// Such as `EngineeringUnits`.
    pub properties: Vec<(QualifiedName, Variant)>,
}

impl Default for FieldMetaData {
    fn default() -> FieldMetaData {
        FieldMetaData {
            name: String::new(),
            description: LocalizedText::default(),
            flags: 0,
            builtin: 0,
            data_type: NodeId::default(),
            value_rank: -1,
            array_dimensions: Vec::new(),
            max_string_length: 0,
            field_id: Guid::default(),
            properties: Vec::new(),
        }
    }
}

impl FieldMetaData {
    /// A scalar field of a built-in type.
    pub fn scalar(name: &str, builtin: BuiltinType) -> FieldMetaData {
        FieldMetaData {
            name: name.to_string(),
            builtin: builtin.id(),
            data_type: NodeId::numeric(0, u32::from(builtin.id())),
            value_rank: -1,
            ..FieldMetaData::default()
        }
    }

    /// The field's built-in type, when it is one this crate can read raw.
    pub fn builtin_type(&self) -> Option<BuiltinType> {
        BuiltinType::from_id(self.builtin)
    }

    /// The display name of the field's engineering unit, from its
    /// EngineeringUnits property (an EUInformation).
    pub fn unit(&self) -> Option<String> {
        for (key, value) in &self.properties {
            if key.name != "EngineeringUnits" {
                continue;
            }
            let Variant::ExtensionObject(object) = value else {
                continue;
            };
            let ExtensionBody::Binary(body) = &object.body else {
                continue;
            };
            // NamespaceUri, UnitId, DisplayName, Description.
            let mut r = Reader::new(body);
            if r.string("a unit").is_err() || r.i32().is_err() {
                continue;
            }
            if let Ok(text) = LocalizedText::read(&mut r) {
                return text.text.filter(|t| !t.is_empty());
            }
        }
        None
    }

    fn read(r: &mut Reader) -> Result<FieldMetaData> {
        Ok(FieldMetaData {
            name: r.string("a field's name")?,
            description: LocalizedText::read(r)?,
            flags: r.u16()?,
            builtin: r.u8("a field's type")?,
            data_type: NodeId::read(r)?,
            value_rank: r.i32()?,
            array_dimensions: r.array(4, "a field's dimensions", |r| r.u32())?,
            max_string_length: r.u32()?,
            field_id: Guid::read(r)?,
            properties: r.array(4, "a field's properties", |r| {
                let key = QualifiedName::read(r)?;
                let value = Variant::read(r, 0)?;
                Ok((key, value))
            })?,
        })
    }

    fn write(&self, w: &mut Writer) -> Result<()> {
        w.string(&self.name)?;
        self.description.write(w)?;
        w.u16(self.flags);
        w.u8(self.builtin);
        self.data_type.write(w)?;
        w.i32(self.value_rank);
        w.array(&self.array_dimensions, "a field's dimensions", |w, d| {
            w.u32(*d);
            Ok(())
        })?;
        w.u32(self.max_string_length);
        self.field_id.write(w);
        w.array(&self.properties, "a field's properties", |w, (k, v)| {
            k.write(w)?;
            v.write(w)
        })
    }
}

/// A data set's metadata.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DataSetMetaData {
    pub namespaces: Vec<String>,
    /// The structure, enumeration and simple types the fields use, kept
    /// as read; this crate does not decode values of them.
    pub types: TypeDescriptions,
    pub name: String,
    pub description: LocalizedText,
    pub fields: Vec<FieldMetaData>,
    pub class_id: Guid,
    pub version: ConfigurationVersion,
}

impl DataSetMetaData {
    pub(crate) fn read(r: &mut Reader) -> Result<DataSetMetaData> {
        let namespaces = r.array(4, "the namespaces", |r| r.string("a namespace"))?;
        let types = TypeDescriptions::read(r)?;
        let name = r.string("a data set's name")?;
        let description = LocalizedText::read(r)?;
        let fields = r.array(40, "the fields", FieldMetaData::read)?;
        if fields.len() > MOST_FIELDS {
            return Err(Error::invalid(format!(
                "metadata describes {} fields, more than {MOST_FIELDS}",
                fields.len()
            )));
        }
        Ok(DataSetMetaData {
            namespaces,
            types,
            name,
            description,
            fields,
            class_id: Guid::read(r)?,
            version: ConfigurationVersion::read(r)?,
        })
    }

    pub(crate) fn write(&self, w: &mut Writer) -> Result<()> {
        w.array(&self.namespaces, "the namespaces", |w, n| w.string(n))?;
        self.types.write(w)?;
        w.string(&self.name)?;
        self.description.write(w)?;
        w.array(&self.fields, "the fields", |w, f| f.write(w))?;
        self.class_id.write(w);
        self.version.write(w);
        Ok(())
    }
}

/// The data type descriptions at the head of metadata (Part 5,
/// DataTypeSchemaHeader).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TypeDescriptions {
    pub structures: Vec<StructureDescription>,
    pub enumerations: Vec<EnumDescription>,
    pub simple: Vec<SimpleTypeDescription>,
}

/// A structure type: its id, name and fields.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StructureDescription {
    pub data_type_id: NodeId,
    pub name: QualifiedName,
    pub default_encoding_id: NodeId,
    pub base_data_type: NodeId,
    /// 0 a structure, 1 with optional fields, 2 a union.
    pub structure_type: i32,
    pub fields: Vec<StructureField>,
}

/// A field of a structure type.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StructureField {
    pub name: String,
    pub description: LocalizedText,
    pub data_type: NodeId,
    pub value_rank: i32,
    pub array_dimensions: Vec<u32>,
    pub max_string_length: u32,
    pub is_optional: bool,
}

/// An enumeration type and its values.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EnumDescription {
    pub data_type_id: NodeId,
    pub name: QualifiedName,
    pub fields: Vec<EnumField>,
    pub builtin: u8,
}

/// One value of an enumeration.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EnumField {
    pub value: i64,
    pub display_name: LocalizedText,
    pub description: LocalizedText,
    pub name: String,
}

/// A type derived from a built-in one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SimpleTypeDescription {
    pub data_type_id: NodeId,
    pub name: QualifiedName,
    pub base_data_type: NodeId,
    pub builtin: u8,
}

impl TypeDescriptions {
    fn read(r: &mut Reader) -> Result<TypeDescriptions> {
        let structures = r.array(10, "the structure types", |r| {
            Ok(StructureDescription {
                data_type_id: NodeId::read(r)?,
                name: QualifiedName::read(r)?,
                default_encoding_id: NodeId::read(r)?,
                base_data_type: NodeId::read(r)?,
                structure_type: r.i32()?,
                fields: r.array(20, "a structure's fields", |r| {
                    Ok(StructureField {
                        name: r.string("a structure field's name")?,
                        description: LocalizedText::read(r)?,
                        data_type: NodeId::read(r)?,
                        value_rank: r.i32()?,
                        array_dimensions: r
                            .array(4, "a structure field's dimensions", |r| r.u32())?,
                        max_string_length: r.u32()?,
                        is_optional: r.boolean("a structure field")?,
                    })
                })?,
            })
        })?;
        let enumerations = r.array(10, "the enumeration types", |r| {
            Ok(EnumDescription {
                data_type_id: NodeId::read(r)?,
                name: QualifiedName::read(r)?,
                fields: r.array(14, "an enumeration's values", |r| {
                    Ok(EnumField {
                        value: r.i64()?,
                        display_name: LocalizedText::read(r)?,
                        description: LocalizedText::read(r)?,
                        name: r.string("an enumeration value's name")?,
                    })
                })?,
                builtin: r.u8("an enumeration's type")?,
            })
        })?;
        let simple = r.array(9, "the simple types", |r| {
            Ok(SimpleTypeDescription {
                data_type_id: NodeId::read(r)?,
                name: QualifiedName::read(r)?,
                base_data_type: NodeId::read(r)?,
                builtin: r.u8("a simple type")?,
            })
        })?;
        Ok(TypeDescriptions {
            structures,
            enumerations,
            simple,
        })
    }

    fn write(&self, w: &mut Writer) -> Result<()> {
        w.array(&self.structures, "the structure types", |w, s| {
            s.data_type_id.write(w)?;
            s.name.write(w)?;
            s.default_encoding_id.write(w)?;
            s.base_data_type.write(w)?;
            w.i32(s.structure_type);
            w.array(&s.fields, "a structure's fields", |w, f| {
                w.string(&f.name)?;
                f.description.write(w)?;
                f.data_type.write(w)?;
                w.i32(f.value_rank);
                w.array(&f.array_dimensions, "dimensions", |w, d| {
                    w.u32(*d);
                    Ok(())
                })?;
                w.u32(f.max_string_length);
                w.boolean(f.is_optional);
                Ok(())
            })
        })?;
        w.array(&self.enumerations, "the enumeration types", |w, e| {
            e.data_type_id.write(w)?;
            e.name.write(w)?;
            w.array(&e.fields, "an enumeration's values", |w, f| {
                w.i64(f.value);
                f.display_name.write(w)?;
                f.description.write(w)?;
                w.string(&f.name)
            })?;
            w.u8(e.builtin);
            Ok(())
        })?;
        w.array(&self.simple, "the simple types", |w, s| {
            s.data_type_id.write(w)?;
            s.name.write(w)?;
            s.base_data_type.write(w)?;
            w.u8(s.builtin);
            Ok(())
        })
    }
}
