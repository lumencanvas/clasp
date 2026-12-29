//! What the gateway learns of the IED on connecting: each point's type
//! and where its quality is, each control's model, and which points each
//! report control block's data set carries. Then the blocks are enabled.

use iec61850_kit::client::{Client, ControlModel, RcbSettings, Report, TypeSpec};
use iec61850_kit::common::Fc;
use std::collections::HashMap;

use super::settings::Rcb;
use super::source::{mms, Source};
use super::value::{descend, quality_path};
use crate::driver::DriverError;

/// A point as the IED has it.
#[derive(Clone, Debug, Default)]
pub(super) struct Known {
    /// Its type, to read structures by name and to write.
    pub spec: Option<TypeSpec>,
    /// Why it has none.
    pub missing: Option<String>,
    /// The MMS name of its data object's quality.
    pub quality: Option<String>,
    /// A control's model, read from the IED.
    pub model: Option<ControlModel>,
}

/// Where a report's member holds a point's value or quality.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub member: usize,
    pub point: usize,
    pub steps: Vec<usize>,
    pub quality: bool,
}

/// A report control block enabled, and what its reports carry.
#[derive(Clone, Debug)]
pub(super) struct Reporting {
    pub reference: String,
    /// What its reports call themselves.
    pub rpt_id: String,
    /// Its data set, `IED1LD0/LLN0$dsMeas`.
    pub data_set: String,
    pub places: Vec<Place>,
}

/// What a point needs learned: its source and whether it is read.
#[derive(Clone, Debug)]
pub(super) struct Wanted {
    pub source: Source,
    pub readable: bool,
}

/// All of it.
#[derive(Debug, Default)]
pub(super) struct Learned {
    pub points: Vec<Known>,
    pub reports: Vec<Reporting>,
    /// Reports that came while the blocks were being enabled: a buffered
    /// block's replay starts at once, and the client keeps only so many.
    pub early: Vec<Report>,
}

/// A failed connection, or what the IED said.
fn soft<T>(r: iec61850_kit::Result<T>) -> iec61850_kit::Result<Result<T, String>> {
    match r {
        Ok(v) => Ok(Ok(v)),
        Err(e) => match super::link::failed(e.clone()) {
            DriverError::Link(_) => Err(e),
            DriverError::Device(why) => Ok(Err(why)),
        },
    }
}

/// Each data object's type, asked once.
struct Types<'c> {
    client: &'c mut Client,
    objects: HashMap<String, Result<TypeSpec, String>>,
}

impl Types<'_> {
    /// The type of `source`'s data object.
    fn object(&mut self, source: &Source) -> iec61850_kit::Result<Result<TypeSpec, String>> {
        let name = source.object();
        if let Some(known) = self.objects.get(&name) {
            return Ok(known.clone());
        }
        let got = soft(self.client.variable_type(&name, source.fc))?;
        self.objects.insert(name, got.clone());
        Ok(got)
    }

    /// The type at `source`, and the steps to it in its data object.
    fn at(
        &mut self,
        source: &Source,
    ) -> iec61850_kit::Result<Result<(TypeSpec, Vec<usize>), String>> {
        Ok(match self.object(source)? {
            Ok(object) => descend(&object, &source.path[1..])
                .map(|(spec, steps)| (spec.clone(), steps))
                .ok_or_else(|| format!("the IED has no {}", source.shown())),
            Err(why) => Err(why),
        })
    }
}

/// Learn the points of `wanted`, then enable `rcbs`, resuming a buffered
/// one after the entry in `entries`.
pub(super) fn learn(
    client: &mut Client,
    wanted: &[Wanted],
    rcbs: &[Rcb],
    entries: &HashMap<String, Vec<u8>>,
) -> iec61850_kit::Result<Learned> {
    let mut types = Types {
        client,
        objects: HashMap::new(),
    };
    let mut points = Vec::with_capacity(wanted.len());
    for w in wanted {
        points.push(known(&mut types, w)?);
    }
    let mut reports = Vec::new();
    let mut early = Vec::new();
    for rcb in rcbs {
        match report(&mut types, rcb, wanted, &points, entries)? {
            Ok(reporting) => reports.push(reporting),
            Err(why) => tracing::warn!(
                "iec61850: report {}: {why}: its points are read",
                rcb.reference
            ),
        }
        while let Some(r) = types.client.next_report(std::time::Duration::ZERO)? {
            early.push(r);
        }
    }
    Ok(Learned {
        points,
        reports,
        early,
    })
}

fn known(types: &mut Types<'_>, w: &Wanted) -> iec61850_kit::Result<Known> {
    let mut k = Known::default();
    let s = &w.source;
    if s.is_control() {
        // Its control value's type, under Oper.
        let oper = Source {
            path: vec![s.path[0].clone(), "Oper".into(), "ctlVal".into()],
            ..s.clone()
        };
        match types.at(&oper)? {
            Ok((spec, _)) => k.spec = Some(spec),
            Err(why) => {
                k.missing = Some(format!("{} is not a control the IED has: {why}", s.shown()))
            }
        }
        match soft(types.client.read_control_model(&s.reference()))? {
            Ok(model) => k.model = Some(model),
            Err(why) => {
                k.missing
                    .get_or_insert(format!("its ctlModel could not be read: {why}"));
            }
        }
        return Ok(k);
    }
    // An IED that does not say its types is still read, its structures
    // as lists; one that says, and has no such attribute, is not.
    if let Ok(object) = types.object(s)? {
        match descend(&object, &s.path[1..]) {
            Some((spec, _)) => k.spec = Some(spec.clone()),
            None => k.missing = Some(format!("the IED has no {}", s.shown())),
        }
    }
    if w.readable && matches!(s.fc, Fc::ST | Fc::MX) {
        if let Ok(object) = types.object(s)? {
            k.quality = quality_path(&object, &s.path).map(|q| {
                let mut path = vec![s.path[0].clone()];
                path.extend(q);
                mms(&s.ld, &s.ln, s.fc, &path)
            });
            // A point that is its own quality has none of its own.
            if k.quality.as_deref() == Some(s.mms().as_str()) {
                k.quality = None;
            }
        }
    }
    Ok(k)
}

/// Read `rcb`, place its data set's members, and enable it.
fn report(
    types: &mut Types<'_>,
    rcb: &Rcb,
    wanted: &[Wanted],
    points: &[Known],
    entries: &HashMap<String, Vec<u8>>,
) -> iec61850_kit::Result<Result<Reporting, String>> {
    let block = match soft(types.client.read_rcb(&rcb.reference, rcb.fc))? {
        Ok(block) => block,
        Err(why) => return Ok(Err(format!("not read: {why}"))),
    };
    let Some((ld, name)) = block.data_set.as_deref().and_then(|d| d.split_once('/')) else {
        return Ok(Err("it has no data set".into()));
    };
    let members = match soft(types.client.data_set_members(ld, name))? {
        Ok(members) => members,
        Err(why) => return Ok(Err(format!("its data set {ld}/{name} not read: {why}"))),
    };
    let mut places = Vec::new();
    for (m, member) in members.iter().enumerate() {
        let Ok(member) = Source::parse(member) else {
            continue;
        };
        let (spec, _) = match types.at(&member)? {
            Ok(found) => found,
            Err(_) => continue,
        };
        for (i, (w, k)) in wanted.iter().zip(points).enumerate() {
            if !w.readable || w.source.is_control() {
                continue;
            }
            if let Some(steps) = within(&member, &spec, &w.source) {
                places.push(Place {
                    member: m,
                    point: i,
                    steps,
                    quality: false,
                });
            }
            if let Some(q) = k.quality.as_deref().and_then(|q| Source::parse(q).ok()) {
                if let Some(steps) = within(&member, &spec, &q) {
                    places.push(Place {
                        member: m,
                        point: i,
                        steps,
                        quality: true,
                    });
                }
            }
        }
    }
    let settings = match entries.get(&rcb.reference) {
        Some(entry) if rcb.buffered() => RcbSettings::new().resume_after(entry.clone()),
        _ => RcbSettings::new(),
    };
    let enabled = match soft(types.client.enable_rcb(&rcb.reference, rcb.fc, &settings))? {
        Ok(enabled) => enabled,
        // The entry may have left the IED's buffer: take what it has.
        Err(_) if settings.entry_id.is_some() => {
            match soft(
                types
                    .client
                    .enable_rcb(&rcb.reference, rcb.fc, &RcbSettings::new()),
            )? {
                Ok(enabled) => enabled,
                Err(why) => return Ok(Err(format!("not enabled: {why}"))),
            }
        }
        Err(why) => {
            return Ok(Err(format!(
                "not enabled (another client may hold it): {why}"
            )))
        }
    };
    // What it holds now; a block that takes no interrogation sends on
    // change only, and its points are read until it does.
    let _ = soft(types.client.general_interrogation(&rcb.reference, rcb.fc))?;
    let rpt_id = enabled
        .rpt_id
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| rcb.reference.clone());
    Ok(Ok(Reporting {
        reference: rcb.reference.clone(),
        rpt_id,
        data_set: format!("{ld}/{name}"),
        places,
    }))
}

/// Where in `member` (of type `spec`) the value at `at` is, if it is in it.
fn within(member: &Source, spec: &TypeSpec, at: &Source) -> Option<Vec<usize>> {
    if member.ld != at.ld || member.ln != at.ln || member.fc != at.fc {
        return None;
    }
    let rest = at.path.strip_prefix(member.path.as_slice())?;
    descend(spec, rest).map(|(_, steps)| steps)
}
