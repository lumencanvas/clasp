//! Looking through the GOOSE on a network: listen for `browse_ms` (a
//! capture is read through at once), then say what was heard. The streams
//! are at the top, by control block; a stream's members, with their values,
//! under it; a structured member's parts under that member.

use iec61850_kit::common::Limits;
use iec61850_kit::pcap::Capture;
use iec61850_kit::proto::data::Value as Mms;
use iec61850_kit::proto::ethernet::{Frame, ETHERTYPE_GOOSE};
use iec61850_kit::proto::goose::GoosePduView;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::super::value::{from_mms, pick};
use super::link::Frames;
use super::member::{control_block, Member};
use super::settings::Settings;
use crate::browse::{Browsed, Found, MOST_FOUND};

/// A stream as last heard.
#[derive(Clone, Debug)]
struct Seen {
    dst: String,
    appid: u16,
    go_id: Option<String>,
    dat_set: String,
    conf_rev: u32,
    st_num: u32,
    simulation: bool,
    nds_com: bool,
    values: Vec<Mms>,
}

/// Listen as `settings` say, then look at `at`: the streams, a stream's
/// members, or a member's parts.
pub async fn browse(settings: &Settings, at: Option<&str>) -> Result<Browsed, String> {
    let settings = settings.clone();
    let seen = tokio::task::spawn_blocking(move || listen(&settings))
        .await
        .map_err(|e| format!("listening: {e}"))??;
    let at = at.map(str::trim).filter(|a| !a.is_empty());
    let mut found = match at {
        None => streams(&seen),
        Some(at) => inside(&seen, at)?,
    };
    let more = found.len() > MOST_FOUND;
    found.truncate(MOST_FOUND);
    Ok(Browsed {
        at: at.unwrap_or("").to_string(),
        found,
        more,
    })
}

fn listen(settings: &Settings) -> Result<BTreeMap<String, Seen>, String> {
    let mut seen = BTreeMap::new();
    let mut take = |frame: &[u8]| hear(frame, &mut seen);
    if let Some(path) = &settings.capture {
        let capture =
            Capture::read(path).map_err(|e| format!("capture {}: {e}", path.display()))?;
        for (_, frame) in &capture.frames {
            take(frame);
        }
    } else {
        let mut frames = Frames::open(settings, &[])?;
        let until = Instant::now() + settings.browse_for;
        let mut dropped = 0;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            let wait = left.min(Duration::from_millis(100));
            frames.next(wait, &mut |_, frame| take(frame), &mut dropped)?;
        }
    }
    if seen.is_empty() {
        let listened = if settings.capture.is_some() {
            "the capture has no GOOSE in it".to_string()
        } else {
            format!(
                "no GOOSE heard in {} s: check the interface and that the switch port sees \
                 the bus (a mirrored port, or the VLAN the IEDs send on)",
                settings.browse_for.as_secs_f64()
            )
        };
        return Err(listened);
    }
    Ok(seen)
}

fn hear(frame: &[u8], seen: &mut BTreeMap<String, Seen>) {
    let Ok(parsed) = Frame::parse(frame) else {
        return;
    };
    if parsed.ethertype != ETHERTYPE_GOOSE {
        return;
    }
    let Ok(pdu) = GoosePduView::parse(parsed.apdu) else {
        return;
    };
    let Ok(values) = pdu.all_data_owned(&Limits::DEFAULT) else {
        return;
    };
    seen.insert(
        pdu.gocb_ref.to_string(),
        Seen {
            dst: parsed.dst.to_string(),
            appid: parsed.appid,
            go_id: pdu.go_id.map(str::to_string),
            dat_set: pdu.dat_set.to_string(),
            conf_rev: pdu.conf_rev,
            st_num: pdu.st_num,
            simulation: pdu.simulation,
            nds_com: pdu.nds_com,
            values,
        },
    );
}

fn streams(seen: &BTreeMap<String, Seen>) -> Vec<Found> {
    seen.iter()
        .map(|(gocb, s)| {
            let n = s.values.len();
            let mut said = format!(
                "APPID {:04X} to {}, data set {}, {n} member{}, confRev {}, stNum {}",
                s.appid,
                s.dst,
                s.dat_set,
                if n == 1 { "" } else { "s" },
                s.conf_rev,
                s.st_num
            );
            if s.simulation {
                said.push_str(", a test (simulated) stream");
            }
            if s.nds_com {
                said.push_str(", needs commissioning");
            }
            Found {
                source: gocb.clone(),
                name: gocb.clone(),
                label: s.go_id.clone().filter(|g| g != gocb),
                class: "object",
                opens: n > 0,
                readable: true,
                description: Some(said),
                ..Default::default()
            }
        })
        .collect()
}

/// The members of a stream, or the parts of a structured member.
fn inside(seen: &BTreeMap<String, Seen>, at: &str) -> Result<Vec<Found>, String> {
    let (gocb, path) = if at.contains('[') {
        let m = Member::parse(at)?;
        (m.gocb, m.path)
    } else {
        let gocb = control_block(at)
            .ok_or_else(|| format!("{at:?} is not a GOOSE control block or member"))?;
        (gocb, Vec::new())
    };
    let s = seen
        .get(&gocb)
        .ok_or_else(|| format!("no GOOSE from {gocb} was heard"))?;
    let values: &[Mms] = match path.split_first() {
        None => &s.values,
        Some((first, rest)) => match s.values.get(*first).and_then(|v| pick(v, rest)) {
            Some(Mms::Structure(parts)) | Some(Mms::Array(parts)) => parts,
            _ => return Err(format!("{at} holds no parts")),
        },
    };
    Ok(values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let mut place = path.clone();
            place.push(i);
            let member = Member {
                gocb: gocb.clone(),
                path: place,
                quality: None,
            };
            let parts = matches!(v, Mms::Structure(_) | Mms::Array(_));
            let source = member.to_string();
            // Shown by its place, and suggested as a point by the block's
            // name and that place: gcbtrip_1.
            let place = source[gocb.len()..].to_string();
            let block = gocb.rsplit('$').next().unwrap_or(&gocb);
            let name = format!(
                "{}_{}",
                block,
                place.trim_matches(['[', ']']).replace('.', "_")
            )
            .to_lowercase();
            Found {
                source,
                name,
                label: Some(place),
                class: if parts { "object" } else { "variable" },
                opens: parts,
                data_type: Some(type_name(v).into()),
                readable: true,
                value: from_mms(v, None).ok(),
                description: is_quality(v).then(|| {
                    "a quality, most likely: name it as q[...] of the value it belongs to"
                        .to_string()
                }),
                ..Default::default()
            }
        })
        .collect())
}

fn type_name(v: &Mms) -> &'static str {
    match v {
        Mms::Boolean(_) => "boolean",
        Mms::Integer(_) => "integer",
        Mms::Unsigned(_) => "unsigned",
        Mms::Float32(_) => "float32",
        Mms::Float64(_) => "float64",
        Mms::BitString { .. } => "bit string",
        Mms::OctetString(_) => "octet string",
        Mms::VisibleString(_) | Mms::MmsString(_) => "string",
        Mms::UtcTime(_) => "time",
        Mms::BinaryTime(_) => "binary time",
        Mms::Structure(_) => "structure",
        Mms::Array(_) => "array",
        _ => "other",
    }
}

/// A 13 bit string: what a quality is.
fn is_quality(v: &Mms) -> bool {
    matches!(v, Mms::BitString { unused: 3, bytes } if bytes.len() == 2)
}
