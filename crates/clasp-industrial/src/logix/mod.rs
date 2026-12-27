//! Allen-Bradley Logix controllers (ControlLogix, CompactLogix,
//! GuardLogix, Micro800) over EtherNet/IP, on the `enip` crate.
//!
//! `logix` talks to the controller behind the device at `host` or
//! `host:port` (44818 unless given). A point's source is a tag's name as
//! Studio 5000 writes it: `Speed`, `Line1.Motor.Amps`, `Recipes[3]`,
//! `Program:MainProgram.Step`, or `Flags.3` for one bit of an integer. The
//! controller says each tag's type, so a point's `type` is optional; give
//! `string` to read a string type of the program's own as text. A STRING
//! is text either way.
//!
//! Each poll group is read in as few Multiple Service Packets as fit, and
//! a write goes in the tag's own type, learned from reading it.
//!
//! Options, beside the common ones: `slot` (0: a CompactLogix; the CPU's
//! slot in a ControlLogix chassis), or `route` instead (port and link
//! pairs, `"1,2,2,10.0.0.9,1,0"`, or `"direct"` for a Micro800),
//! `messaging` (`connected` or `unconnected`; `connected`, which falls
//! back by itself), and `timeout_ms` (3000).

mod browse;
mod settings;
mod value;

use async_trait::async_trait;
use clasp_core::Value;
use enip::{Client, Error, TagPath, Type};

use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};
pub use browse::browse;
pub use settings::{Settings, OPTIONS};

/// A point as the driver keeps it.
struct Spot {
    path: TagPath,
    kind: Option<Kind>,
    readable: bool,
    /// The tag's type and, for a structure, its bytes, as last read.
    seen: Option<(Type, usize)>,
}

/// A Logix controller for the gateway.
pub struct LogixDriver {
    settings: Settings,
    spots: Vec<Spot>,
    /// The readable points of each poll group.
    groups: Vec<Vec<usize>>,
    client: Option<Client>,
}

impl LogixDriver {
    /// A driver for `device`'s points, each source a tag's name.
    pub fn new(settings: Settings, device: &Device) -> Result<LogixDriver, String> {
        let spots = device
            .points
            .iter()
            .map(|p| {
                let path =
                    TagPath::parse(&p.source).map_err(|e| format!("point {:?}: {e}", p.name))?;
                Ok(Spot {
                    path,
                    kind: p.kind,
                    readable: p.access.readable(),
                    seen: None,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut groups = vec![Vec::new(); device.groups.len().max(1)];
        for (i, p) in device.points.iter().enumerate() {
            if spots[i].readable {
                if let Some(group) = groups.get_mut(p.group) {
                    group.push(i);
                }
            }
        }
        Ok(LogixDriver {
            settings,
            spots,
            groups,
            client: None,
        })
    }

    fn client(&mut self) -> Result<&mut Client, DriverError> {
        self.client
            .as_mut()
            .ok_or_else(|| DriverError::Link("not connected".into()))
    }

    /// What a failed call means for the driver: a refusal of the point,
    /// or a connection to make again.
    fn failed(&mut self, error: Error) -> DriverError {
        if error.is_link() {
            self.client = None;
            DriverError::Link(error.to_string())
        } else {
            DriverError::Device(error.to_string())
        }
    }

    /// The type to write to point `index` in, and its size for a
    /// structure: as last read, else read now.
    async fn write_type(&mut self, index: usize) -> Result<(Type, usize), DriverError> {
        if let Some(seen) = self.spots[index].seen {
            return Ok(seen);
        }
        let path = self.spots[index].path.clone();
        match self.client()?.read_tag(&path).await {
            Ok(value) => {
                let seen = shape(&value);
                self.spots[index].seen = Some(seen);
                Ok(seen)
            }
            Err(e) => match (
                self.spots[index].kind.and_then(value::type_for),
                e.is_link(),
            ) {
                // A tag that cannot be read (its External Access is write
                // only) is written in the point's type.
                (Some(ty), false) => Ok((ty, 0)),
                _ => Err(self.failed(e)),
            },
        }
    }
}

/// A value's type, and its bytes for a structure.
fn shape(value: &enip::Value) -> (Type, usize) {
    match value {
        enip::Value::Struct { data, .. } => (value.ty(), data.len()),
        _ => (value.ty(), 0),
    }
}

#[async_trait]
impl Driver for LogixDriver {
    fn describe(&self) -> String {
        format!("logix {} {}", self.settings.addr, self.settings.place)
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        let client = Client::connect(self.settings.addr.as_str(), self.settings.options.clone())
            .await
            .map_err(|e| DriverError::Link(e.to_string()))?;
        if let Some(identity) = client.identity() {
            tracing::info!(
                "logix {}: {} (revision {}.{}), {:?} messaging",
                self.settings.addr,
                identity.product_name,
                identity.revision.0,
                identity.revision.1,
                client.messaging()
            );
        }
        self.client = Some(client);
        Ok(())
    }

    async fn disconnect(&mut self) {
        if let Some(client) = self.client.take() {
            client.close().await;
        }
    }

    async fn poll(
        &mut self,
        group: usize,
        out: &mut Vec<(usize, Reading)>,
    ) -> Result<(), DriverError> {
        let indexes = self.groups.get(group).cloned().unwrap_or_default();
        if indexes.is_empty() {
            return Ok(());
        }
        let paths: Vec<TagPath> = indexes
            .iter()
            .map(|&i| self.spots[i].path.clone())
            .collect();
        let values = match self.client()?.read_many(&paths).await {
            Ok(values) => values,
            Err(e) => return Err(self.failed(e)),
        };
        for (&i, value) in indexes.iter().zip(values) {
            let reading = match value {
                Ok(value) => {
                    self.spots[i].seen = Some(shape(&value));
                    value::reading(&value, self.spots[i].kind)
                }
                Err(why) => Reading::Bad(why.to_string()),
            };
            out.push((i, reading));
        }
        Ok(())
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        let path = self.spots[index].path.clone();
        let value = if path.bit().is_some() {
            enip::Value::Bool(crate::datatype::truthy(raw).map_err(DriverError::Device)?)
        } else {
            let (ty, size) = self.write_type(index).await?;
            value::to_value(raw, ty, size).map_err(DriverError::Device)?
        };
        match self.client()?.write_tag(&path, &value).await {
            Ok(()) => Ok(()),
            Err(e) => Err(self.failed(e)),
        }
    }
}

/// How the Logix gateway reads points: a tag's name each, typed by the
/// controller, so a `type` is optional and a byte order means nothing.
pub struct LogixSources;

impl Sources for LogixSources {
    fn resolve(
        &self,
        point: &PointConfig,
        kind: Option<Kind>,
        _access: Access,
    ) -> Result<Option<Kind>, String> {
        let path = TagPath::parse(&point.source).map_err(|e| e.to_string())?;
        if point.order.is_some() {
            return Err("a Logix value is typed by the controller, so it takes no order".into());
        }
        match (path.bit(), kind) {
            (_, Some(kind @ (Kind::Bcd16 | Kind::Bcd32))) => {
                Err(format!("{} is for register devices", kind.name()))
            }
            (Some(_), Some(kind)) if kind != Kind::Bool => Err(format!(
                "{} is one bit: a bool, not a {}",
                point.source.trim(),
                kind.name()
            )),
            (Some(_), _) => Ok(Some(Kind::Bool)),
            (None, kind) => Ok(kind),
        }
    }
}

#[cfg(test)]
mod tests;
