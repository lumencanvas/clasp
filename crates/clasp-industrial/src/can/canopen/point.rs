//! A CANopen gateway's points: each one's source parsed, and its type
//! from the point, else the EDS file.

use tokio::time::Instant;

use crate::datatype::Kind;
use crate::driver::Sources;
use crate::point::{Access, PointConfig};

use super::settings::Settings;
use super::source::{Source, What};
use super::value::DataType;

pub(super) struct Pt {
    pub source: Source,
    /// Its type: the point's own, else the EDS file's; none until read,
    /// and then by its size.
    pub ty: Option<DataType>,
    pub readable: bool,
    pub group: usize,
    /// When a PDO last brought it.
    pub pdo_at: Option<Instant>,
    /// Its size as last read, for a write when nothing says its type.
    pub size: Option<usize>,
}

impl Pt {
    pub fn parse(
        source: &str,
        kind: Option<Kind>,
        settings: &Settings,
    ) -> Result<(Source, Option<DataType>), String> {
        let source = Source::parse(source, &settings.eds)?;
        let What::Object { index, sub } = source.what else {
            return Ok((source, None));
        };
        let said = settings
            .eds
            .of(source.node)
            .and_then(|d| d.entries.get(&(index, sub)))
            .and_then(|e| e.data_type);
        let ty = match kind {
            // The EDS file's own type when the point's is the same kind,
            // which keeps an UNSIGNED24 three bytes long.
            Some(kind) if said.and_then(DataType::kind) == Some(kind) => said,
            Some(kind) => Some(
                DataType::from_kind(kind)
                    .ok_or_else(|| format!("a CANopen object is not a {}", kind.name()))?,
            ),
            None => said,
        };
        Ok((source, ty))
    }
}

/// How the CANopen gateway reads points: objects, typed by the point or
/// the EDS file, and a node's state and emergencies, read only.
pub struct CanopenSources {
    pub settings: Settings,
}

impl Sources for CanopenSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        access: Access,
    ) -> Result<Option<Kind>, String> {
        if point.order.is_some() {
            return Err("CANopen objects are little endian: a point takes no order".into());
        }
        let (source, ty) = Pt::parse(&point.source, kind, &self.settings)?;
        match source.what {
            What::Emcy if access.writable() => Err("an emergency is read only".into()),
            What::Emcy | What::State => Ok(None),
            What::Object { index, sub } => {
                if let Some(entry) = self
                    .settings
                    .eds
                    .of(source.node)
                    .and_then(|d| d.entries.get(&(index, sub)))
                {
                    if access.writable() && !entry.write {
                        return Err(format!(
                            "the EDS file says {index:04X}.{sub} ({}) is read only",
                            entry.full_name()
                        ));
                    }
                }
                Ok(kind.or_else(|| ty.and_then(DataType::kind)))
            }
        }
    }
}

/// What a write to a node's state sends: the NMT command for the state
/// named.
pub(super) fn nmt_command(value: &clasp_core::Value) -> Result<u8, String> {
    let clasp_core::Value::String(text) = value else {
        return Err(
            "a node's state is written as a name: operational, stopped, pre-operational, reset or reset communication"
                .into(),
        );
    };
    Ok(match super::eds::normalize(text).as_str() {
        "operational" | "start" => 0x01,
        "stopped" | "stop" => 0x02,
        "pre operational" | "preoperational" => 0x80,
        "reset" | "reset node" => 0x81,
        "reset communication" => 0x82,
        other => {
            return Err(format!(
                "{other:?} is not a state: operational, stopped, pre-operational, reset or reset communication"
            ))
        }
    })
}
