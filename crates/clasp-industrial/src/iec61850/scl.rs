//! Points from an IED's SCL file (ICD, IID, CID or SCD), as the IED's
//! configuration tool writes it: every member of every data set, which is
//! what the engineer chose to report, and every controllable object with
//! its state.

use iec61850_kit::common::{ControlModel, Fc};
use iec61850_kit::model::{DataAttribute, DataObject, Fcda, IedModel, LogicalNode, OsiAddress};
use iec61850_kit::scl::Scl;
use std::collections::HashSet;

use crate::browse::point_name;
use crate::point::PointConfig;

/// What an SCL file says of one IED.
#[derive(Debug, Default)]
pub struct FromScl {
    pub points: Vec<PointConfig>,
    /// How the IED is addressed, from the file's `Communication`.
    pub address: Option<OsiAddress>,
}

/// The points and address of the IED named `ied` (or the only IED) in
/// `xml`.
pub fn read(xml: &str, ied: Option<&str>) -> Result<FromScl, String> {
    let scl = Scl::parse(xml).map_err(|e| format!("scl: {e}"))?;
    let names = scl.ied_names();
    let ied = match ied.map(str::trim).filter(|n| !n.is_empty()) {
        Some(want) if !names.iter().any(|n| n == want) => {
            return Err(format!(
                "scl: the file has no IED {want:?} (it has {})",
                list(&names)
            ))
        }
        Some(want) => Some(want),
        None if names.len() > 1 => {
            return Err(format!(
                "scl: the file has {} IEDs ({}): give one as `ied`",
                names.len(),
                list(&names)
            ))
        }
        None => None,
    };
    let model = scl.model(ied).map_err(|e| format!("scl: {e}"))?;
    // The access point the IED serves MMS on, where it has several.
    let address = model
        .osi_address(None)
        .or_else(|| model.access_points.iter().find_map(|a| a.address.as_ref()))
        .cloned();
    Ok(FromScl {
        points: points(&model),
        address,
    })
}

pub(super) fn list(names: &[String]) -> String {
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

/// Point names and addresses for an IED's objects, each given once.
pub(super) struct Namer {
    /// Whether the logical device goes in front (an IED of several, or a
    /// file of several IEDs).
    several: bool,
    names: HashSet<String>,
    addresses: HashSet<String>,
}

impl Namer {
    pub(super) fn new(several: bool) -> Namer {
        Namer {
            several,
            names: HashSet::new(),
            addresses: HashSet::new(),
        }
    }

    /// The name and address of `parts` of `ld`/`ln` under `fc`, a
    /// control's (`operate`) or its value's.
    pub(super) fn name(
        &mut self,
        ld: &str,
        ln: &str,
        parts: &[String],
        fc: Fc,
        operate: bool,
    ) -> (String, String) {
        let mut segments = vec![ln.to_string()];
        if self.several {
            segments.insert(0, ld.to_string());
        }
        segments.extend(parts.iter().cloned());
        let flat = segments.join("_");
        let mut address: Vec<String> = segments
            .iter()
            .map(|s| point_name(s, &mut HashSet::new()))
            .collect();
        if operate {
            address.push("operate".into());
        }
        let base = address.join("/");
        let mut address = base.clone();
        let mut n = 1;
        while !self.addresses.insert(address.clone()) {
            n += 1;
            let fc = fc.as_str().to_lowercase();
            address = if n == 2 {
                format!("{base}_{fc}")
            } else {
                format!("{base}_{fc}_{n}")
            };
        }
        let flat = if operate {
            format!("{flat}_operate")
        } else {
            flat
        };
        (point_name(&flat, &mut self.names), address)
    }
}

/// The points of `model`: data set members first, then controls.
pub fn points(model: &IedModel) -> Vec<PointConfig> {
    let mut namer = Namer::new(model.logical_devices.len() > 1);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut add = |ld: &str, ln: &str, parts: &[String], fc: Fc, unit, description, write| {
        let source = format!("{ld}/{ln}.{}[{}]", parts.join("."), fc.as_str());
        if !seen.insert(source.clone()) {
            return;
        }
        let (name, address) = namer.name(ld, ln, parts, fc, write);
        out.push(PointConfig {
            name,
            address: Some(address),
            source,
            unit,
            description,
            access: write.then(|| "write".to_string()),
            ..Default::default()
        });
    };
    for ld in &model.logical_devices {
        for ln in &ld.logical_nodes {
            for set in &ln.data_sets {
                // A value's quality and time ride along with it, so a
                // member that is only those of a value in the set is not
                // a point of its own.
                let valued: HashSet<_> = set
                    .members
                    .iter()
                    .filter(|m| !beside(m))
                    .map(|m| (&m.ld_inst, &m.prefix, &m.ln_class, &m.ln_inst, &m.do_name))
                    .collect();
                for member in &set.members {
                    let key = (
                        &member.ld_inst,
                        &member.prefix,
                        &member.ln_class,
                        &member.ln_inst,
                        &member.do_name,
                    );
                    if beside(member) && valued.contains(&key) {
                        continue;
                    }
                    let Some(target) = model.logical_device_by_inst(&member.ld_inst) else {
                        continue;
                    };
                    let ln_name = format!("{}{}{}", member.prefix, member.ln_class, member.ln_inst);
                    let node = target.logical_nodes.iter().find(|n| n.name == ln_name);
                    let object = node.and_then(|n| object(n, &member.do_name));
                    let parts = member_parts(member, node);
                    add(
                        &target.name,
                        &ln_name,
                        &parts,
                        member.fc,
                        object.and_then(|o| unit(model, o)),
                        object.and_then(described),
                        false,
                    );
                }
            }
        }
    }
    for ld in &model.logical_devices {
        for ln in &ld.logical_nodes {
            for object in &ln.data_objects {
                let reference = format!("{}/{}.{}", ld.name, ln.name, object.name);
                let controlled = model
                    .control_model(&reference)
                    .is_some_and(|m| m != ControlModel::StatusOnly);
                if !controlled || !has(object, "Oper", Fc::CO) {
                    continue;
                }
                let parts = [object.name.clone()];
                if has(object, "stVal", Fc::ST) {
                    let state = [object.name.clone(), "stVal".to_string()];
                    add(
                        &ld.name,
                        &ln.name,
                        &state,
                        Fc::ST,
                        None,
                        described(object),
                        false,
                    );
                }
                add(
                    &ld.name,
                    &ln.name,
                    &parts,
                    Fc::CO,
                    None,
                    described(object),
                    true,
                );
            }
        }
    }
    out
}

/// A member that is a data object's quality or time.
pub(super) fn beside(member: &Fcda) -> bool {
    matches!(member.da_name.as_deref(), Some("q" | "t"))
}

/// The data object `name` (dots for sub objects) of `ln`.
pub(super) fn object<'m>(ln: &'m LogicalNode, name: &str) -> Option<&'m DataObject> {
    let mut parts = name.split('.');
    let first = parts.next()?;
    let mut found = ln.data_objects.iter().find(|o| o.name == first)?;
    for part in parts {
        found = found.sub_objects.iter().find(|o| o.name == part)?;
    }
    Some(found)
}

fn has(object: &DataObject, name: &str, fc: Fc) -> bool {
    object
        .attributes
        .iter()
        .any(|a| a.name == name && a.fc == fc)
}

/// A member's path below its logical node, its array index (`ix`) put on
/// the last part that is an array.
pub(super) fn member_parts(member: &Fcda, ln: Option<&LogicalNode>) -> Vec<String> {
    let mut parts: Vec<String> = member.do_name.split('.').map(str::to_string).collect();
    let attribute: Vec<String> = member
        .da_name
        .iter()
        .flat_map(|d| d.split('.'))
        .map(str::to_string)
        .collect();
    let Some(ix) = member.ix else {
        parts.extend(attribute);
        return parts;
    };
    // Which part is the array: walk the data objects, then the
    // attributes, the member names.
    let mut array = None;
    let mut object: Option<&DataObject> = None;
    for (i, name) in parts.iter().enumerate() {
        let found = match object {
            None if i == 0 => ln.and_then(|l| l.data_objects.iter().find(|o| &o.name == name)),
            None => None,
            Some(o) => o.sub_objects.iter().find(|s| &s.name == name),
        };
        let Some(found) = found else {
            object = None;
            break;
        };
        if found.count.is_some() {
            array = Some(i);
        }
        object = Some(found);
    }
    let mut level: Option<&[DataAttribute]> = object.map(|o| o.attributes.as_slice());
    for (i, name) in attribute.iter().enumerate() {
        let Some(found) = level.and_then(|l| l.iter().find(|a| &a.name == name)) else {
            break;
        };
        if found.count.is_some() {
            array = Some(parts.len() + i);
        }
        level = Some(found.children.as_slice());
    }
    parts.extend(attribute);
    let at = array.unwrap_or(parts.len() - 1);
    if let Some(part) = parts.get_mut(at) {
        part.push_str(&format!("({ix})"));
    }
    parts
}

/// A measurement's unit, from its `units` (SI unit and multiplier).
pub(super) fn unit(model: &IedModel, object: &DataObject) -> Option<String> {
    let units = object.attributes.iter().find(|a| a.name == "units")?;
    let part = |name: &str| units.children.iter().find(|c| c.name == name);
    let si = symbol(model, part("SIUnit")?)?;
    if si.is_empty() || si == "none" {
        return None;
    }
    let multiplier = part("multiplier")
        .and_then(|m| symbol(model, m))
        .filter(|m| m != "none");
    Some(format!("{}{si}", multiplier.unwrap_or_default()))
}

/// An enumerated attribute's symbol, as the file gives it or by its ordinal.
fn symbol(model: &IedModel, attribute: &DataAttribute) -> Option<String> {
    let text = attribute.value.as_deref()?.trim();
    match text.parse::<i64>() {
        Ok(ord) => model
            .enum_type(attribute.type_id.as_deref()?)
            .and_then(|e| e.symbol(ord))
            .map(str::to_string),
        Err(_) => Some(text.to_string()),
    }
}

/// The object's description (`d`), if the file gives one.
pub(super) fn described(object: &DataObject) -> Option<String> {
    object
        .attributes
        .iter()
        .find(|a| a.name == "d")
        .and_then(|a| a.value.clone())
        .filter(|d| !d.trim().is_empty())
}

#[cfg(test)]
#[path = "scl_tests.rs"]
mod tests;
