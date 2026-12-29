//! Looking through an IED for points: its logical devices, their logical
//! nodes, each node's data objects under each functional constraint, and
//! their attributes, with the values the leaves hold now. A node's report
//! control blocks are shown too, for the `reports` option.

use iec61850_kit::common::Fc;
use iec61850_kit::proto::data::Value as Mms;
use tokio::sync::mpsc;

use super::link::Link;
use super::source::Source;
use super::value::from_mms;
use super::Settings;
use crate::browse::{Browsed, Found, MOST_FOUND};

/// Constraints of control blocks and logs, not points.
const BLOCKS: [Fc; 7] = [Fc::RP, Fc::BR, Fc::LG, Fc::GO, Fc::GS, Fc::MS, Fc::US];

/// Look through the IED `settings` reach, at `at`: its logical devices
/// when `None`, a device's nodes at `IED1LD0`, a node's data objects at
/// `IED1LD0/MMXU1`, and what is in one at a source such as
/// `IED1LD0/MMXU1.TotW[MX]`.
pub async fn browse(settings: &Settings, at: Option<&str>) -> Result<Browsed, String> {
    let at = at
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let (to, _heard) = mpsc::unbounded_channel();
    let link = Link::open(&settings.addr, settings.timeout, &settings.addressing, to)
        .await
        .map_err(|e| e.to_string())?;
    let looking = at.clone();
    let (mut found, leaves) = link
        .call(move |c| -> iec61850_kit::Result<Result<_, String>> {
            let Some(at) = looking else {
                let found = c
                    .server_directory()?
                    .into_iter()
                    .map(|ld| folder(&ld, &ld))
                    .collect();
                return Ok(Ok((found, Vec::new())));
            };
            let Some((ld, rest)) = at.split_once('/') else {
                let names = c.logical_device_directory(&at)?;
                let found = names
                    .iter()
                    .filter(|n| !n.contains('$'))
                    .map(|ln| object(&format!("{at}/{ln}"), ln, None, true))
                    .collect();
                return Ok(Ok((found, Vec::new())));
            };
            let names = c.logical_device_directory(ld)?;
            if !rest.contains(['.', '$', '[']) {
                return Ok(Ok((node(ld, rest, &names), Vec::new())));
            }
            let source = match Source::parse(&at) {
                Ok(source) => source,
                Err(why) => return Ok(Err(why)),
            };
            Ok(Ok(inside(&source, &names)))
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e: String| e)?;
    let more = found.len() > MOST_FOUND;
    found.truncate(MOST_FOUND);
    // The leaves' values now, in reads of a few at a time.
    let wanted: Vec<(usize, String, Fc)> = leaves
        .into_iter()
        .filter(|(i, _, _)| *i < found.len())
        .collect();
    if !wanted.is_empty() {
        let values = link
            .call(move |c| {
                let mut all = Vec::new();
                for chunk in wanted.chunks(32) {
                    let refs: Vec<(&str, Fc)> =
                        chunk.iter().map(|(_, n, f)| (n.as_str(), *f)).collect();
                    let got = c.read_many_results(&refs)?;
                    all.extend(chunk.iter().map(|(i, _, _)| *i).zip(got));
                }
                Ok(all)
            })
            .await
            .unwrap_or_default();
        for (i, got) in values {
            if let Ok(v) = got {
                found[i].data_type = Some(type_name(&v).into());
                found[i].value = from_mms(&v, None).ok();
            }
        }
    }
    Ok(Browsed {
        at: at.unwrap_or_default(),
        found,
        more,
    })
}

fn folder(source: &str, name: &str) -> Found {
    Found {
        source: source.into(),
        name: name.into(),
        class: "folder",
        opens: true,
        ..Found::default()
    }
}

fn object(source: &str, name: &str, label: Option<String>, opens: bool) -> Found {
    Found {
        source: source.into(),
        name: name.into(),
        label,
        class: "object",
        opens,
        ..Found::default()
    }
}

/// A node's data objects, one for each constraint they are under, and its
/// report control blocks.
fn node(ld: &str, ln: &str, names: &[String]) -> Vec<Found> {
    let prefix = format!("{ln}$");
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for name in names.iter().filter_map(|n| n.strip_prefix(&prefix)) {
        let mut parts = name.split('$');
        let (Some(fc_text), Some(object_name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Some(fc) = Fc::parse(fc_text) else {
            continue;
        };
        if !seen.insert((fc_text.to_string(), object_name.to_string())) {
            continue;
        }
        let source = format!("{ld}/{ln}.{object_name}[{fc_text}]");
        if matches!(fc, Fc::RP | Fc::BR) {
            found.push(Found {
                description: Some(format!(
                    "a {} report control block: give {ld}/{ln}${fc_text}${object_name} in reports",
                    if fc == Fc::BR {
                        "buffered"
                    } else {
                        "unbuffered"
                    }
                )),
                ..object(
                    &source,
                    object_name,
                    Some(format!("{object_name} [{fc_text}]")),
                    false,
                )
            });
        } else if BLOCKS.contains(&fc) || fc == Fc::XX {
            continue;
        } else if fc == Fc::CO {
            found.push(Found {
                class: "variable",
                writable: true,
                description: Some("a control: write it to operate".into()),
                label: Some(format!("{object_name} [CO]")),
                ..object(&source, object_name, None, false)
            });
        } else {
            let label = Some(format!("{object_name} [{fc_text}]"));
            found.push(object(&source, object_name, label, true));
        }
    }
    found
}

/// What is in `source`, a data object or a part of one: each part one
/// level down, and the leaves to read (their index in the list, MMS name
/// and constraint).
fn inside(source: &Source, names: &[String]) -> (Vec<Found>, Vec<(usize, String, Fc)>) {
    let own = source.mms();
    let item = own.split_once('/').map_or(own.as_str(), |(_, item)| item);
    let prefix = format!("{item}$");
    let below: Vec<&str> = names
        .iter()
        .filter_map(|n| n.strip_prefix(&prefix))
        .collect();
    let mut found = Vec::new();
    let mut leaves = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for rest in &below {
        let part = rest.split('$').next().unwrap_or_default();
        if !seen.insert(part) {
            continue;
        }
        let mut path = source.path.clone();
        path.push(part.to_string());
        let child = Source {
            path,
            ..source.clone()
        };
        let opens = below.iter().any(|r| r.starts_with(&format!("{part}$")));
        let fc = source.fc.as_str();
        let label = Some(format!("{part} [{fc}]"));
        let mut f = object(&child.shown(), part, label, opens);
        if !opens {
            f.class = "variable";
            f.readable = true;
            f.writable = matches!(
                source.fc,
                Fc::SP | Fc::SE | Fc::SV | Fc::CF | Fc::DC | Fc::BL
            );
            leaves.push((found.len(), child.mms(), source.fc));
        }
        found.push(f);
    }
    (found, leaves)
}

/// What the IED's value is, in IEC 61850's words where it is plain.
fn type_name(v: &Mms) -> &'static str {
    match v {
        Mms::Boolean(_) => "BOOLEAN",
        Mms::Integer(_) => "INT",
        Mms::Unsigned(_) => "INT unsigned",
        Mms::Float32(_) => "FLOAT32",
        Mms::Float64(_) => "FLOAT64",
        Mms::VisibleString(_) => "VisString",
        Mms::MmsString(_) => "Unicode string",
        Mms::OctetString(_) => "Octet string",
        Mms::BitString { .. } => "bit string",
        Mms::UtcTime(_) => "Timestamp",
        Mms::Structure(_) => "structure",
        Mms::Array(_) => "array",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_lists_its_objects_by_constraint_and_its_reports() {
        let names: Vec<String> = [
            "LLN0",
            "LLN0$BR$brcb01",
            "LLN0$BR$brcb01$RptEna",
            "LLN0$ST$Mod",
            "LLN0$ST$Mod$stVal",
            "LLN0$CO$Mod",
            "LLN0$CO$Mod$Oper",
            "LLN0$GO$gcb01",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let found = node("IED1LD0", "LLN0", &names);
        let got: Vec<(&str, &str)> = found.iter().map(|f| (f.source.as_str(), f.class)).collect();
        assert_eq!(
            got,
            [
                ("IED1LD0/LLN0.brcb01[BR]", "object"),
                ("IED1LD0/LLN0.Mod[ST]", "object"),
                ("IED1LD0/LLN0.Mod[CO]", "variable"),
            ]
        );
        assert!(found[0]
            .description
            .as_deref()
            .unwrap()
            .contains("IED1LD0/LLN0$BR$brcb01"));
        assert!(found[2].writable);

        let source = Source::parse("IED1LD0/LLN0.Mod[ST]").unwrap();
        let (found, leaves) = inside(&source, &names);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].source, "IED1LD0/LLN0.Mod.stVal[ST]");
        assert_eq!(found[0].class, "variable");
        assert!(found[0].readable && !found[0].writable);
        assert_eq!(
            leaves,
            [(0, "IED1LD0/LLN0$ST$Mod$stVal".to_string(), Fc::ST)]
        );
    }
}
