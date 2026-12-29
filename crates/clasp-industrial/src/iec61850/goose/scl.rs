//! GOOSE streams and points from an SCL file, an SCD for a whole station
//! or one IED's ICD or CID: each `GSEControl`, with the address its
//! `Communication` gives, and the members of the data set it sends.
//!
//! A member that is a value has its quality beside it when the data set
//! carries the same object's `q`. A whole data object (`PTRC1.Tr[ST]`)
//! or a structured attribute (`Hz.mag[MX]`) is sent as a structure, and
//! each of its values is a point of its own, the object's `q` its
//! quality; its time is left out, as the GOOSE frame has its own.

use iec61850_kit::common::Fc;
use iec61850_kit::model::{DataAttribute, DataObject, DataSet, Fcda, IedModel};
use iec61850_kit::scl::Scl;
use serde_json::{json, Value as Json};

use super::super::scl::{beside, described, list, member_parts, object, unit, Namer};
use super::member::Member;
use crate::point::PointConfig;

/// What an SCL file says of the GOOSE it describes.
#[derive(Debug, Default)]
pub struct FromScl {
    pub points: Vec<PointConfig>,
    /// The streams, as the `streams` option takes them.
    pub streams: Vec<Json>,
}

/// The GOOSE of the IED named `ied` in `xml`, or of every IED in it.
pub fn read(xml: &str, ied: Option<&str>) -> Result<FromScl, String> {
    let scl = Scl::parse(xml).map_err(|e| format!("scl: {e}"))?;
    let names = scl.ied_names();
    let chosen = match ied.map(str::trim).filter(|n| !n.is_empty()) {
        Some(want) if !names.iter().any(|n| n == want) => {
            return Err(format!(
                "scl: the file has no IED {want:?} (it has {})",
                list(&names)
            ))
        }
        Some(want) => vec![want.to_string()],
        None => names,
    };
    let models = chosen
        .iter()
        .map(|name| {
            scl.model(Some(name))
                .map_err(|e| format!("scl: IED {name}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let devices: usize = models.iter().map(|m| m.logical_devices.len()).sum();
    let mut namer = Namer::new(devices > 1);
    let mut found = FromScl::default();
    for model in &models {
        for ld in &model.logical_devices {
            for ln in &ld.logical_nodes {
                for gcb in &ln.gse_controls {
                    let gocb = format!("{}/{}$GO${}", ld.name, ln.name, gcb.name);
                    let mut stream = json!({ "gocb": gocb, "conf_rev": gcb.conf_rev });
                    if let Some(address) = &gcb.address {
                        stream["mac"] = json!(address.mac.to_string());
                        stream["appid"] = json!(format!("{:04X}", address.appid));
                    }
                    found.streams.push(stream);
                    if let Some(set) = gcb.dat_set.as_deref().and_then(|d| model.data_set(ln, d)) {
                        members(model, &gocb, set, &mut namer, &mut found.points);
                    }
                }
            }
        }
    }
    Ok(found)
}

/// Whether `a` and `b` are members of one data object.
fn same_object(a: &Fcda, b: &Fcda) -> bool {
    (
        &a.ld_inst,
        &a.prefix,
        &a.ln_class,
        &a.ln_inst,
        &a.do_name,
        a.fc,
    ) == (
        &b.ld_inst,
        &b.prefix,
        &b.ln_class,
        &b.ln_inst,
        &b.do_name,
        b.fc,
    )
}

/// The points of `set`'s members, sent by `gocb`.
fn members(
    model: &IedModel,
    gocb: &str,
    set: &DataSet,
    namer: &mut Namer,
    out: &mut Vec<PointConfig>,
) {
    for (i, member) in set.members.iter().enumerate() {
        // A quality or time beside its value rides along with it.
        let valued = set
            .members
            .iter()
            .any(|m| !beside(m) && same_object(m, member));
        if beside(member) && valued {
            continue;
        }
        let Some(target) = model.logical_device_by_inst(&member.ld_inst) else {
            continue;
        };
        let ln = format!("{}{}{}", member.prefix, member.ln_class, member.ln_inst);
        let node = target.logical_nodes.iter().find(|n| n.name == ln);
        let object = node.and_then(|n| object(n, &member.do_name));
        let at = Place {
            ld: &target.name,
            ln: &ln,
            fc: member.fc,
            unit: object.and_then(|o| unit(model, o)),
            description: object.and_then(described),
        };
        let parts = member_parts(member, node);
        match member.da_name.as_deref() {
            Some(da) => {
                let quality = set
                    .members
                    .iter()
                    .position(|m| same_object(m, member) && m.da_name.as_deref() == Some("q"));
                let names: Vec<&str> = da.split('.').collect();
                let children = object
                    .and_then(|o| attribute(o, &names))
                    .map_or(&[][..], |a| a.children.as_slice());
                let path = vec![i];
                let quality = quality.map(|q| vec![q]);
                leaves(&at, gocb, children, path, parts, &quality, namer, out);
            }
            None => {
                // A whole data object: its attributes under the member's
                // constraint, in order. One with sub objects mixes them in
                // an order the model does not keep, so it is one point.
                let parts_of: Vec<&DataAttribute> = match object {
                    Some(o) if o.sub_objects.is_empty() => {
                        o.attributes.iter().filter(|a| a.fc == member.fc).collect()
                    }
                    _ => Vec::new(),
                };
                if parts_of.is_empty() {
                    leaves(&at, gocb, &[], vec![i], parts, &None, namer, out);
                    continue;
                }
                let quality = parts_of
                    .iter()
                    .position(|a| a.name == "q")
                    .map(|k| vec![i, k]);
                for (k, a) in parts_of.iter().enumerate() {
                    if matches!(a.name.as_str(), "q" | "t") {
                        continue;
                    }
                    let mut named = parts.clone();
                    named.push(a.name.clone());
                    leaves(
                        &at,
                        gocb,
                        &a.children,
                        vec![i, k],
                        named,
                        &quality,
                        namer,
                        out,
                    );
                }
            }
        }
    }
}

/// Where a member's points are, and what they are said to be.
struct Place<'a> {
    ld: &'a str,
    ln: &'a str,
    fc: Fc,
    unit: Option<String>,
    description: Option<String>,
}

/// A point for each value under `children` (or the one value, with none).
#[allow(clippy::too_many_arguments)]
fn leaves(
    at: &Place<'_>,
    gocb: &str,
    children: &[DataAttribute],
    path: Vec<usize>,
    parts: Vec<String>,
    quality: &Option<Vec<usize>>,
    namer: &mut Namer,
    out: &mut Vec<PointConfig>,
) {
    if children.is_empty() {
        let (name, address) = namer.name(at.ld, at.ln, &parts, at.fc, false);
        let member = Member {
            gocb: gocb.to_string(),
            path,
            quality: quality.clone(),
        };
        out.push(PointConfig {
            name,
            address: Some(address),
            source: member.to_string(),
            unit: at.unit.clone(),
            description: at.description.clone(),
            ..Default::default()
        });
        return;
    }
    for (c, child) in children.iter().enumerate() {
        let mut path = path.clone();
        path.push(c);
        let mut parts = parts.clone();
        parts.push(child.name.clone());
        leaves(at, gocb, &child.children, path, parts, quality, namer, out);
    }
}

/// The attribute `names` (with its structure's parts) of `object`.
fn attribute<'m>(object: &'m DataObject, names: &[&str]) -> Option<&'m DataAttribute> {
    let (first, rest) = names.split_first()?;
    let mut found = object.attributes.iter().find(|a| a.name == *first)?;
    for name in rest {
        found = found.children.iter().find(|c| c.name == *name)?;
    }
    Some(found)
}
